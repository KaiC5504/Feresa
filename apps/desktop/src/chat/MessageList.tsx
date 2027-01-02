import {
  batch,
  createComputed,
  createEffect,
  createMemo,
  createSignal,
  For,
  type JSX,
  on,
  onCleanup,
  onMount,
  Show,
  untrack,
  useContext,
} from "solid-js";
import { useIsHere, useMoves } from "../devices/context";
import { MoveCard } from "../devices/MoveCard";
import type { Compacting } from "../protocol/Compacting";
import type { Move } from "../protocol/Move";
import { Skeleton } from "../ui/Skeleton";
import { AnswerLine } from "./AnswerLine";
import { CompactCard, landedState, leave } from "./CompactCard";
import { type Fork, ForkTool } from "./Fork";
import { ChatIcon } from "./icons";
import { Queue } from "./Queue";
import { ItemView } from "./items/ItemView";
import { StepRun } from "./items/StepRun";
import "./MessageList.css";
import { createNews, onFinished, PresenceContext } from "./news";
import { RewindTool } from "./Rewind";
import { sameIds, type ThreadStore } from "./threadStore";
import { TurnLine } from "./TurnLine";
import { type Turn, type TurnRows, turnOpen, turnRows } from "./turns";
import { createWaiting } from "./waiting";
import { asksAtEnd } from "./waitingCards";
import { WaitingRow } from "./WaitingRow";

/** Height assumed for an item until it has been measured. */
const ESTIMATE = 96;
const PIN_SLACK = 2;
/** The scroll position of a list with no rows yet: they come in at its end, not at its top. */
const AT_END = Number.POSITIVE_INFINITY;
/** The room between the last row and the message box over the list. */
const DOCK_GAP = 24;
/** What stays in sight above the first new message when the chat opens at it. */
const ABOVE_NEW = 56;
/** How long a card gone to stays lit, as `chat-lit` in MessageList.css has it. */
export const LIT_MS = 1600;
/** How long a step has to be out of sight, or back in it, before that counts: scrolling past it does not. */
const PASSING_MS = 400;
/** Older pages loaded at most to find where the new messages begin. */
const PAGES_TO_NEW = 5;
/** The row of a compaction under way, last in the list, where its finished notice will land. */
const COMPACTING_ROW = "live:compacting";
/** The row that says the agent is at work while nothing at the end of its turn moves; last in the list. */
const WAITING_ROW = "live:waiting";
/** The queued messages, which go out one by one after the turn. */
const QUEUE_ROW = "live:queue";
/** The row of the session's move to another device, after everything else. */
const MOVE_ROW = "live:move";

/** An item to bring into sight, loaded already; each one made is gone to once. */
export type GoTo = { itemId: string };

/**
 * The thread's rows, windowed: only those within about one screen of the viewport are in the document,
 * and in the first frame only those in sight.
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
  /** Goes up as the owner sends a message, which takes the list to its end. */
  sends?: number;
  goTo?: GoTo;
  /** Told which steps at the end wait for the owner's OK with their buttons below what is on screen. */
  onAsksBelow?(ids: string[]): void;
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
  /** Where the scroll area begins in the window. */
  let scrollerTop = 0;
  const heights = new Map<string, number>();
  const [measured, setMeasured] = createSignal(0);
  const [scrollTop, setScrollTop] = createSignal(AT_END);
  const [viewport, setViewport] = createSignal(0);
  /** How much of the scroll area's foot the message box lies over. */
  const [covered, setCovered] = createSignal(0);
  const readCovered = () =>
    setCovered(Math.max(0, (Number.parseFloat(getComputedStyle(scroller).paddingBottom) || 0) - DOCK_GAP));
  const [pinned, setPinned] = createSignal(true);
  /**
   * Whether the rows a screen above and below are drawn too. An opened chat first paints the rows in
   * sight alone: those around them are over half of the work, and nobody sees them yet.
   */
  const [around, setAround] = createSignal(false);
  const [loadingOlder, setLoadingOlder] = createSignal(false);

  const isPresent = useContext(PresenceContext);
  const present = () => isPresent(props.threadId);
  const news = createNews(store, present);
  const rows = createMemo<TurnRows>((before) => {
    const asked = props.asked;
    const ids = store.ids();
    // Nothing a reader is scrolled up in folds away under them.
    const held = before === undefined || untrack(pinned) ? new Set<string>() : before.held;
    const shown = asked === undefined ? ids : ids.filter((id) => id !== asked);
    return turnRows(store, shown, store.inTurn(), {
      stateOf: news.stateOf,
      held,
      lined: before?.marks ?? new Set<string>(),
    });
  });
  onFinished(
    () => rows().said,
    () => store.phase() === "ready",
    (ids) => {
      // Following the end, they see it come in.
      if (present() && pinned()) news.watched(ids);
    },
  );
  const newest = createMemo(() => [...rows().marks].filter(([, mark]) => mark.state === "new").map(([id]) => id), undefined, {
    equals: sameIds,
  });
  createComputed(
    on(newest, (now, before) => {
      const lines = untrack(rows).rowOf;
      news.leave((before ?? []).filter((id) => !now.includes(id) && lines.get(id) === id));
    }),
  );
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
  let lastLive: Compacting | undefined;
  createComputed(() => (lastLive = compacting() ?? lastLive));
  createComputed(
    on(
      live,
      (now, before) => {
        const ids = untrack(store.ids);
        if (now) {
          lastBeforeLive = ids.at(-1);
          return;
        }
        if (!before) return;
        const at = lastBeforeLive === undefined ? -1 : ids.lastIndexOf(lastBeforeLive);
        // With that item gone from the list, which notice landed in the card's place cannot be told.
        if (lastBeforeLive !== undefined && at === -1) return;
        for (const id of ids.slice(at + 1)) {
          const body = untrack(store.item(id)).body;
          if (body.type === "notice" && body.compacted !== undefined) landedState(store, id)[1]({ left: leave(lastLive!) });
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
      const top = scrollTop() === AT_END ? off[count]! - view : scrollTop() - spaceTop;
      const margin = around() ? view : 0;
      const from = top - margin;
      const to = top + view + margin;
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

  /**
   * The first new message, while the list waits at it instead of following the end: until the owner
   * is there, and the older messages that may hold an earlier one are in.
   */
  let anchor: string | undefined;
  const follows = () => pinned() || anchor !== undefined;

  /** Places the list at its end, or as close to it as leaves the first new message in sight. */
  function stick() {
    const end = scroller.scrollHeight - scroller.clientHeight;
    const at = anchor === undefined ? undefined : positions().get(anchor);
    scroller.scrollTop = at === undefined ? end : Math.min(end, spaceTop + offsets()[at]! - ABOVE_NEW);
    placed = scroller.scrollTop;
    batch(() => {
      setScrollTop(keys().length === 0 ? AT_END : placed);
      if (at !== undefined) setPinned(atEnd());
    });
  }

  /** Places the list by its new heights, `shift` of which came in above what is read. */
  function place(shift: number) {
    // Read first: a list that got shorter has the browser cap the scroll position at its new end.
    const at = scroller.scrollTop;
    setMeasured((n) => n + 1);
    if (follows()) stick();
    else if (shift !== 0) {
      scroller.scrollTop = at + shift;
      setScrollTop(scroller.scrollTop);
    }
  }

  /** Places the list by its rows' new heights; false when none of them changed. */
  function resize(rows: Iterable<[HTMLElement, number]>) {
    const off = offsets();
    const index = positions();
    let shift = 0;
    let changed = false;
    for (const [el, height] of rows) {
      const id = el.dataset.rowId;
      // A hidden tab lays nothing out; keeping the old heights stops every item rendering at once.
      if (id === undefined || height === 0) continue;
      const old = heights.get(id) ?? ESTIMATE;
      if (Math.abs(height - old) < 0.5) continue;
      heights.set(id, height);
      changed = true;
      const i = index.get(id);
      if (i !== undefined && spaceTop + off[i]! + old <= scroller.scrollTop) shift += height - old;
    }
    if (changed) place(shift);
    return changed;
  }

  /** The rows among what changed size, taking in the scroll area itself in its turn. */
  function* rowsIn(entries: ResizeObserverEntry[]): Iterable<[HTMLElement, number]> {
    for (const entry of entries) {
      const el = entry.target as HTMLElement;
      if (el !== scroller) yield [el, entry.borderBoxSize[0]?.blockSize ?? el.offsetHeight];
      else if (scroller.clientHeight > 0) {
        const { top } = scroller.getBoundingClientRect();
        setViewport(scroller.clientHeight);
        readCovered();
        // Its content box also shrinks when the composer grows (a pasted image, another line), which
        // would push the end of a list the reader is following under the composer.
        if (follows()) stick();
        else if (top !== scrollerTop) {
          // What waits on top of the chat came, went or opened: the text being read stays where it is.
          scroller.scrollTop += top - scrollerTop;
          setScrollTop(scroller.scrollTop);
        }
        scrollerTop = top;
      }
    }
  }

  const observer = new ResizeObserver((entries) => void resize(rowsIn(entries)));
  onCleanup(() => observer.disconnect());

  onMount(() => {
    spaceTop = space.offsetTop;
    scrollerTop = scroller.getBoundingClientRect().top;
    setViewport(scroller.clientHeight);
    readCovered();
    observer.observe(scroller);
  });

  /**
   * Measures the shown rows and places the list until nothing changes, all before the browser paints.
   * The observer alone leaves rows brought in by its own scroll unmeasured until the next frame, so an
   * opened chat showed a frame short of its end, then jumped. A reader who does not follow the end keeps
   * what they read in place.
   */
  function settle() {
    for (let pass = 0; pass < 8; pass++) {
      const rows = [...(rowsEl.children as HTMLCollectionOf<HTMLElement>)];
      if (!resize(rows.map((el) => [el, el.getBoundingClientRect().height]))) return;
    }
  }

  let pages = 0;
  /** Whether there can be new messages before the first one loaded. */
  const newBefore = () => {
    const from = news.base()?.to_ms;
    const first = store.ids()[0];
    return from !== undefined && first !== undefined && store.hasOlder() && untrack(store.item(first)).at_ms > from;
  };
  const [placedOnce, setPlacedOnce] = createSignal(false);

  createEffect(
    on(keys, (now, before) => {
      if (!follows()) return;
      stick();
      // Out of this update, so each pass sees the rows and heights the last one put in the document.
      if (!before?.length && now.length > 0) queueMicrotask(settle);
    }),
  );
  const wasNew = new Set<string>();
  createEffect(
    on(newest, (now) => {
      const first = now[0];
      const isFirst = first !== undefined && !wasNew.has(first);
      for (const id of now) wasNew.add(id);
      // Opened at it, or left there while the owner is away, but never pulled away from what they read.
      if (!isFirst || !follows()) return;
      anchor = first;
      stick();
      queueMicrotask(settle);
    }),
  );
  createEffect(() => {
    const searching = newBefore() && pages < PAGES_TO_NEW;
    newest();
    if (!present() || searching || loadingOlder()) return;
    // They are there now: from here the list moves only with them, or with its end.
    queueMicrotask(() => {
      settle();
      anchor = undefined;
    });
  });
  createEffect(() => {
    if (store.phase() === "ready") queueMicrotask(() => setPlacedOnce(true));
  });
  createEffect(() => {
    if (!placedOnce() || viewport() === 0 || around()) return;
    let painted: ReturnType<typeof setTimeout> | undefined;
    const frame = requestAnimationFrame(() => {
      painted = setTimeout(() => {
        setAround(true);
        settle();
      });
    });
    onCleanup(() => {
      cancelAnimationFrame(frame);
      clearTimeout(painted);
    });
  });

  const waitingAtEnd = createMemo(() => asksAtEnd(store), [], { equals: sameIds });
  const asksBelow = createMemo(
    () => {
      if (pinned() || waitingAtEnd().length === 0) return [];
      const off = offsets();
      const foot = scrollTop() + viewport() - covered() + PIN_SLACK;
      return waitingAtEnd().filter((id) => {
        const at = positions().get(id);
        return at !== undefined && spaceTop + off[at + 1]! > foot;
      });
    },
    [],
    { equals: sameIds },
  );
  createEffect(
    on(
      asksBelow,
      (ids) => {
        const timer = setTimeout(() => props.onAsksBelow?.(ids), PASSING_MS);
        onCleanup(() => clearTimeout(timer));
      },
      { defer: true },
    ),
  );

  // What the owner reads: an answer whose end is on screen while they are there.
  createEffect(() => {
    if (!placedOnce() || !present()) return;
    const { said } = rows();
    news.base();
    const off = offsets();
    const top = scrollTop();
    const height = viewport();
    const unread = news.unread(said);
    if (unread.length === 0 || height === 0) return;
    const foot = top + height - covered() + PIN_SLACK;
    const seen = unread.filter(({ id }) => {
      const at = positions().get(id);
      if (at === undefined || !heights.has(id)) return false;
      const end = spaceTop + off[at + 1]!;
      return end > top && end <= foot;
    });
    news.read(seen, said, !newBefore());
  });

  function loadOlder() {
    if (loadingOlder() || !store.hasOlder()) return;
    setLoadingOlder(true);
    // Anchored on an item, not a row: older steps can join the first run and change its key.
    const first = store.ids()[0];
    void store
      .loadOlder()
      .then(() => {
        if (follows()) return stick();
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
    if (store.phase() !== "ready" || loadingOlder()) return;
    if (newBefore() && pages < PAGES_TO_NEW) pages++;
    else if (scrollTop() !== AT_END && scrollTop() - spaceTop >= viewport()) return;
    loadOlder();
  });

  const atEnd = () => scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= PIN_SLACK;

  const onScroll = () => {
    const own = Math.abs(scroller.scrollTop - placed) < 1;
    placed = Number.NaN;
    if (!own) anchor = undefined;
    batch(() => {
      setScrollTop(scroller.scrollTop);
      if (!own) setPinned(atEnd());
    });
  };

  const onWheel = (event: WheelEvent) => {
    anchor = undefined;
    if (event.deltaY < 0 && scroller.scrollTop > 0) setPinned(false);
  };

  const jump = () => {
    anchor = undefined;
    setPinned(true);
    stick();
  };
  createEffect(on(() => props.sends, jump, { defer: true }));

  /** The row just gone to, lit for a moment. */
  const [lit, setLit] = createSignal<string>();
  function show({ itemId }: GoTo) {
    anchor = rows().rowOf.get(itemId);
    if (anchor === undefined) return;
    stick();
    settle();
    setLit(anchor);
    anchor = undefined;
  }
  createEffect(on(() => props.goTo, (to) => to && show(to), { defer: true }));
  createEffect(() => {
    if (lit() === undefined) return;
    const timer = setTimeout(() => setLit(undefined), LIT_MS);
    onCleanup(() => clearTimeout(timer));
  });

  function toggleTurn(key: string) {
    anchor = undefined;
    // The list following its end would carry the line away from the reader.
    setPinned(false);
    turnOpen(store, key)[1]((open) => !open);
    requestAnimationFrame(() => setPinned(atEnd()));
  }

  return (
    <>
      <div class="chat-scroll" ref={scroller} onScroll={onScroll} onWheel={onWheel}>
        <Show when={store.phase() === "loading"}>
          <div class="chat-loading in-stack" aria-label="Loading the chat">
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
                const plain = (content: JSX.Element) => (
                  <div class="chat-row" ref={row} data-row-id={id}>
                    {content}
                  </div>
                );
                if (id === WAITING_ROW)
                  return plain(
                    <Show when={waiting()}>
                      {(since) => <WaitingRow since={since()} doing={store.making()} agent={store.thread()?.agent === "codex" ? "Codex" : "Claude"} />}
                    </Show>,
                  );
                if (id === QUEUE_ROW) return plain(<Queue store={store} threadId={props.threadId} settle={settle} />);
                if (id === MOVE_ROW)
                  return plain(
                    <Show when={move()}>
                      {(now) => (
                        <MoveCard
                          move={now()}
                          from={moves.from(props.store.thread()?.id ?? "")}
                          kind={moves.kindOf(now().device_id)}
                          reached={moves.reached(now())}
                          reach={moves.reachOf(now().device_id)}
                          stillHere={moves.stillHere(now())}
                          onTryAgain={async () => props.onTryMoveAgain?.()}
                          onUseHere={() => props.onUseHere?.()}
                        />
                      )}
                    </Show>,
                  );
                if (id === COMPACTING_ROW)
                  return plain(
                    <Show when={compacting()}>
                      {(now) => <CompactCard compacting={now()} present={present} />}
                    </Show>,
                  );
                if (rows().turns.has(id)) {
                  // The last known, for the moment between the turn going and its row.
                  const turn = createMemo<Turn>((before) => rows().turns.get(id) ?? before, rows().turns.get(id)!);
                  return plain(<TurnLine turn={turn()} store={store} here={here()} open={turnOpen(store, id)[0]()} onToggle={() => toggleTurn(id)} />);
                }
                return (
                  <Show
                    when={run()}
                    fallback={
                      <div
                        class="chat-row"
                        classList={{ "chat-lit": lit() === id }}
                        ref={row}
                        data-row-id={id}
                        data-item-id={id}
                        data-answer={rows().marks.get(id)?.place}
                      >
                        <Show when={rows().marks.get(id)}>
                          {(mark) => <AnswerLine id={id} at={mark().at} state={mark().state} present={present} />}
                        </Show>
                        <ItemView id={id} store={store} />
                        <Show when={branches() && store.kindOf(id) === "user_message"}>
                          <div class="message-tools in-row" data-mine>
                            <Show when={here() && !store.running()}>
                              <RewindTool store={store} threadId={props.threadId} itemId={id} />
                            </Show>
                          </div>
                        </Show>
                        <Show when={branches() && here() && rows().replies.has(id) && props.onFork}>
                          {(fork) => (
                            <div class="message-tools in-row">
                              <ForkTool store={store} itemId={id} onFork={fork()} />
                            </div>
                          )}
                        </Show>
                      </div>
                    }
                  >
                    {plain(<StepRun ids={() => run() ?? []} store={store} />)}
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
