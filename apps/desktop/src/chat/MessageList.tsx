import {
  batch,
  createComputed,
  createEffect,
  createMemo,
  createSignal,
  For,
  on,
  onCleanup,
  onMount,
  Show,
  untrack,
} from "solid-js";
import { useIsHere, useMoves } from "../devices/context";
import { MoveCard } from "../devices/MoveCard";
import type { Move } from "../protocol/Move";
import { Skeleton } from "../ui/Skeleton";
import { CompactCard, landedState } from "./CompactCard";
import { type Fork, ForkTool } from "./Fork";
import { ChatIcon } from "./icons";
import { Queue } from "./Queue";
import { ItemView } from "./items/ItemView";
import { setRunOpen, StepRun } from "./items/StepRun";
import "./MessageList.css";
import { RewindTool } from "./Rewind";
import type { ThreadStore } from "./threadStore";
import { TurnLine } from "./TurnLine";
import { type Turn, turnOpen, turnRows } from "./turns";
import { createWaiting } from "./waiting";
import { WaitingRow } from "./WaitingRow";

/** Height assumed for an item until it has been measured. */
const ESTIMATE = 96;
const PIN_SLACK = 2;
/** The row of a compaction under way, last in the list, where its finished notice will land. */
const COMPACTING_ROW = "live:compacting";
/** The row that says the agent is at work while nothing at the end of its turn moves; last in the list. */
const WAITING_ROW = "live:waiting";
/** The queued messages, which go out one by one after the turn. */
const QUEUE_ROW = "live:queue";
/** The row of the session's move to another device, after everything else. */
const MOVE_ROW = "live:move";

function sameIds(a: string[], b: string[]) {
  return a.length === b.length && a.every((id, i) => id === b[i]);
}

/**
 * The thread's rows, windowed: only those within about one screen of the viewport are in the document.
 * A row is one item, a run of steps drawn as one line, or the line a finished turn is folded behind.
 * Heights are measured as items render and estimated until then; a change above the viewport is
 * offset in the scroll position so nothing on screen moves.
 */
export function MessageList(props: {
  store: ThreadStore;
  threadId: string;
  /** The question asked in the message box's place, which has no row until it is answered. */
  asked?: string;
  move?: Move;
  onTryMoveAgain?(): Promise<void>;
  onUseHere?(): void;
  onFork?: Fork;
}) {
  const store = props.store;
  const moves = useMoves();
  const move = createMemo(() => (store.phase() === "ready" ? props.move : undefined));
  const here = useIsHere(store);
  let scroller!: HTMLDivElement;
  let space!: HTMLDivElement;
  let rowsEl!: HTMLDivElement;
  // The list's distance from the top of the scroll area: its padding, read once.
  let spaceTop = 0;
  const heights = new Map<string, number>();
  const [measured, setMeasured] = createSignal(0);
  const [scrollTop, setScrollTop] = createSignal(0);
  const [viewport, setViewport] = createSignal(0);
  const [pinned, setPinned] = createSignal(true);
  const [loadingOlder, setLoadingOlder] = createSignal(false);

  const rows = createMemo(() => {
    const asked = props.asked;
    const ids = store.ids();
    return turnRows(store, asked === undefined ? ids : ids.filter((id) => id !== asked), store.running());
  });
  /** Its messages can be gone back to and its replies forked, though not while the agent works. */
  const branches = () => store.thread()?.agent === "claude";
  // Steps the reader has scrolled up to do not fold away under them as the turn ends.
  const liveTurn = createMemo(() => [...rows().turns].find(([, turn]) => turn.live)?.[0]);
  createComputed(
    on(liveTurn, (now, before) => {
      if (before !== undefined && now !== before && !untrack(pinned)) turnOpen(store, before)[1](true);
    }),
  );
  // Not before the snapshot: a chat's remembered meta may hold a compaction that has since ended.
  const compacting = createMemo(() => (store.phase() === "ready" ? store.meta().compacting : undefined));
  const waiting = createWaiting(store, compacting);
  const keys = createMemo(
    () => {
      // A turn the move cut off keeps its status, but nothing works on it here.
      const live = compacting() ? [COMPACTING_ROW] : waiting() === undefined || !here() ? [] : [WAITING_ROW];
      if (store.queued().length > 0) live.push(QUEUE_ROW);
      if (move() !== undefined) live.push(MOVE_ROW);
      return live.length === 0 ? rows().keys : [...rows().keys, ...live];
    },
    undefined,
    { equals: sameIds },
  );
  const positions = createMemo(() => new Map(keys().map((id, i) => [id, i])));

  // The finished notice that lands where the live card was keeps the card's height, so nothing moves.
  // It arrives in the same update that ends the compaction, after the last item there was when it began.
  const live = createMemo(() => compacting() !== undefined);
  let lastBeforeLive: string | undefined;
  let lastShown: number | undefined;
  createComputed(
    on(
      live,
      (now, before) => {
        const ids = untrack(store.ids);
        if (now) {
          lastBeforeLive = ids.at(-1);
          lastShown = undefined;
          return;
        }
        if (!before) return;
        const at = lastBeforeLive === undefined ? -1 : ids.lastIndexOf(lastBeforeLive);
        // With that item gone from the list, which notice landed in the card's place cannot be told.
        if (lastBeforeLive !== undefined && at === -1) return;
        for (const id of ids.slice(at + 1)) {
          const body = untrack(store.item(id)).body;
          if (body.type === "notice" && body.compacted !== undefined) landedState(store, id)[1]({ shown: lastShown });
        }
      },
    ),
  );

  const offsets = createMemo(() => {
    measured();
    const ids = keys();
    const out = new Float64Array(ids.length + 1);
    for (let i = 0; i < ids.length; i++) out[i + 1] = out[i]! + (heights.get(ids[i]!) ?? ESTIMATE);
    return out;
  });

  const range = createMemo(
    () => {
      const off = offsets();
      const count = off.length - 1;
      const view = viewport();
      const top = scrollTop() - spaceTop;
      const from = top - view;
      const to = top + 2 * view;
      let low = 0;
      let high = count;
      while (low < high) {
        const mid = (low + high) >> 1;
        if (off[mid + 1]! <= from) low = mid + 1;
        else high = mid;
      }
      const start = low;
      let end = start;
      while (end < count && off[end]! < to) end++;
      return { start, end: Math.max(end, Math.min(count, start + 1)) };
    },
    undefined,
    { equals: (a, b) => a.start === b.start && a.end === b.end },
  );

  const visible = createMemo(() => keys().slice(range().start, range().end), undefined, { equals: sameIds });

  // Where the list last scrolled itself. The scroll event for that arrives a frame later, often after
  // newly shown rows have grown the list, and must not read as the reader leaving the bottom.
  let placed = Number.NaN;

  function stick() {
    scroller.scrollTop = scroller.scrollHeight - scroller.clientHeight;
    placed = scroller.scrollTop;
    setScrollTop(placed);
  }

  const observer = new ResizeObserver((entries) => {
    const off = offsets();
    const index = positions();
    let shift = 0;
    let changed = false;
    for (const entry of entries) {
      const el = entry.target as HTMLElement;
      if (el === scroller) {
        if (scroller.clientHeight > 0) {
          setViewport(scroller.clientHeight);
          // Its content box also shrinks when the composer grows (a pasted image, another line), which
          // would push the end of a list the reader is following under the composer.
          if (pinned()) stick();
        }
        continue;
      }
      const id = el.dataset.rowId;
      const height = entry.borderBoxSize[0]?.blockSize ?? el.offsetHeight;
      // A hidden tab lays nothing out; keeping the old heights stops every item rendering at once.
      if (id === undefined || height === 0) continue;
      const old = heights.get(id) ?? ESTIMATE;
      if (Math.abs(height - old) < 0.5) continue;
      heights.set(id, height);
      changed = true;
      const i = index.get(id);
      if (i !== undefined && spaceTop + off[i]! + old <= scroller.scrollTop) shift += height - old;
    }
    if (!changed) return;
    setMeasured((n) => n + 1);
    if (pinned()) stick();
    else if (shift !== 0) {
      scroller.scrollTop += shift;
      setScrollTop(scroller.scrollTop);
    }
  });
  onCleanup(() => observer.disconnect());

  onMount(() => {
    spaceTop = space.offsetTop;
    setViewport(scroller.clientHeight);
    observer.observe(scroller);
  });

  /**
   * Measures the shown rows and places the list until nothing changes, all before the browser paints.
   * The observer alone leaves rows brought in by its own scroll unmeasured until the next frame, so an
   * opened chat showed a frame short of its end, then jumped.
   */
  function settle() {
    for (let pass = 0; pass < 8; pass++) {
      let changed = false;
      for (const el of rowsEl.children as HTMLCollectionOf<HTMLElement>) {
        const id = el.dataset.rowId;
        const height = el.getBoundingClientRect().height;
        if (id === undefined || height === 0) continue;
        if (Math.abs(height - (heights.get(id) ?? ESTIMATE)) < 0.5) continue;
        heights.set(id, height);
        changed = true;
      }
      if (!changed) return;
      setMeasured((n) => n + 1);
      if (pinned()) stick();
    }
  }

  createEffect(
    on(keys, (now, before) => {
      if (!pinned()) return;
      stick();
      // Out of this update, so each pass sees the rows and heights the last one put in the document.
      if (!before?.length && now.length > 0) queueMicrotask(settle);
    }),
  );

  function loadOlder() {
    if (loadingOlder() || !store.hasOlder()) return;
    setLoadingOlder(true);
    // Anchored on an item, not a row: older steps can join the first run and change its key.
    const first = store.ids()[0];
    void store
      .loadOlder()
      .then(() => {
        if (pinned()) return stick();
        const key = first === undefined ? undefined : rows().rowOf.get(first);
        const at = key === undefined ? 0 : (positions().get(key) ?? 0);
        const added = offsets()[at] ?? 0;
        // Older items went in above: move down by their height so the reader stays where they were.
        scroller.scrollTop += added;
        setScrollTop(scroller.scrollTop);
      })
      .finally(() => setLoadingOlder(false));
  }

  createEffect(() => {
    if (store.phase() === "ready" && scrollTop() - spaceTop < viewport()) loadOlder();
  });

  const atEnd = () => scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= PIN_SLACK;

  const onScroll = () => {
    const own = Math.abs(scroller.scrollTop - placed) < 1;
    placed = Number.NaN;
    batch(() => {
      setScrollTop(scroller.scrollTop);
      if (!own) setPinned(atEnd());
    });
  };

  const onWheel = (event: WheelEvent) => {
    if (event.deltaY < 0 && scroller.scrollTop > 0) setPinned(false);
  };

  const jump = () => {
    setPinned(true);
    stick();
  };

  function toggleTurn(key: string) {
    // The list following its end would carry the line away from the reader.
    setPinned(false);
    turnOpen(store, key)[1]((open) => !open);
    requestAnimationFrame(() => setPinned(atEnd()));
  }

  createEffect(
    on(store.revealed, (request) => {
      if (request === undefined) return;
      const turn = rows().hiddenIn.get(request.itemId);
      if (turn !== undefined) turnOpen(store, turn)[1](true);
      const key = rows().rowOf.get(request.itemId);
      const at = key === undefined ? undefined : positions().get(key);
      if (key === undefined || at === undefined) return;
      setPinned(false);
      scroller.scrollTop = spaceTop + offsets()[at]!;
      setScrollTop(scroller.scrollTop);
      const run = rows().runs.get(key);
      if (run === undefined && turn === undefined) return;
      // Inside a run or a folded turn: go to the item once what was opened is laid out.
      if (run !== undefined) setRunOpen(store, run, true);
      requestAnimationFrame(() => {
        const item = [...scroller.querySelectorAll<HTMLElement>("[data-item-id]")].find(
          (el) => el.dataset.itemId === request.itemId,
        );
        if (item === undefined) return;
        scroller.scrollTop += item.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
        setScrollTop(scroller.scrollTop);
      });
    }),
  );

  return (
    <>
      <div class="chat-scroll" ref={scroller} onScroll={onScroll} onWheel={onWheel}>
        <Show when={store.phase() === "loading"}>
          <div class="chat-loading" aria-label="Loading the chat">
            <Skeleton width="40%" />
            <Skeleton width="90%" />
            <Skeleton width="75%" />
          </div>
        </Show>
        <Show when={store.phase() === "ready" && store.ids().length === 0 && store.queued().length === 0 && waiting() === undefined && move() === undefined}>
          <p class="chat-empty">Nothing here yet. Write to {store.thread()?.agent === "codex" ? "Codex" : "Claude"} below.</p>
        </Show>
        <div class="chat-space" ref={space} style={{ height: `${offsets()[offsets().length - 1] ?? 0}px` }}>
          <div class="chat-window" ref={rowsEl} style={{ transform: `translateY(${offsets()[range().start] ?? 0}px)` }}>
            <For each={visible()}>
              {(id) => {
                // A row turns from one step into a run in place, so each element is watched for as long as it is shown.
                const row = (el: HTMLDivElement) => {
                  observer.observe(el);
                  onCleanup(() => observer.unobserve(el));
                };
                const run = () => rows().runs.get(id);
                if (id === WAITING_ROW) {
                  return (
                    <div class="chat-row" ref={row} data-row-id={id}>
                      <Show when={waiting()}>
                        {(since) => (
                          <WaitingRow since={since()} agent={store.thread()?.agent === "codex" ? "Codex" : "Claude"} />
                        )}
                      </Show>
                    </div>
                  );
                }
                if (id === QUEUE_ROW) {
                  return (
                    <div class="chat-row" ref={row} data-row-id={id}>
                      <Queue store={store} threadId={props.threadId} settle={settle} />
                    </div>
                  );
                }
                if (id === MOVE_ROW) {
                  return (
                    <div class="chat-row" ref={row} data-row-id={id}>
                      <Show when={move()}>
                        {(now) => (
                          <MoveCard
                            move={now()}
                            thisKind={moves.thisKind()}
                            kind={moves.kindOf(now().device_id)}
                            reached={moves.reached(now())}
                            reach={moves.reachOf(now().device_id)}
                            stillHere={moves.stillHere(now())}
                            onTryAgain={async () => props.onTryMoveAgain?.()}
                            onUseHere={() => props.onUseHere?.()}
                          />
                        )}
                      </Show>
                    </div>
                  );
                }
                if (id === COMPACTING_ROW) {
                  return (
                    <div class="chat-row" ref={row} data-row-id={id}>
                      <Show when={compacting()}>
                        {(now) => <CompactCard compacting={now()} onShown={(tokens) => (lastShown = tokens)} />}
                      </Show>
                    </div>
                  );
                }
                if (rows().turns.has(id)) {
                  // The last known, for the moment between the turn going and its row.
                  const turn = createMemo<Turn>((before) => rows().turns.get(id) ?? before, rows().turns.get(id)!);
                  return (
                    <div class="chat-row" ref={row} data-row-id={id}>
                      <TurnLine turn={turn()} store={store} here={here()} open={turnOpen(store, id)[0]()} onToggle={() => toggleTurn(id)} />
                    </div>
                  );
                }
                return (
                  <Show
                    when={run()}
                    fallback={
                      <div class="chat-row" ref={row} data-row-id={id} data-item-id={id}>
                        <ItemView id={id} store={store} />
                        <Show when={branches() && store.kindOf(id) === "user_message"}>
                          <div class="message-tools" data-mine>
                            <Show when={here() && !store.running()}>
                              <RewindTool store={store} threadId={props.threadId} itemId={id} />
                            </Show>
                          </div>
                        </Show>
                        <Show when={branches() && here() && rows().replies.has(id) && props.onFork}>
                          {(fork) => (
                            <div class="message-tools">
                              <ForkTool store={store} itemId={id} onFork={fork()} />
                            </div>
                          )}
                        </Show>
                      </div>
                    }
                  >
                    <div class="chat-row" ref={row} data-row-id={id}>
                      <StepRun ids={() => run() ?? []} store={store} />
                    </div>
                  </Show>
                );
              }}
            </For>
          </div>
        </div>
      </div>
      <Show when={!pinned()}>
        <button type="button" class="chat-jump" onClick={jump}>
          <ChatIcon name="down" />
          Jump to latest
        </button>
      </Show>
    </>
  );
}
