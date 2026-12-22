/** How long a press is held still before the item lifts. */
export const LONG_PRESS_MS = 200;
/** How far the pointer may wander during that press; further, and it was a click or a scroll. */
export const SLOP_PX = 4;
/** How long a moved item takes to land in its slot: on a drop, on Esc and on a keyboard move. */
export const SETTLE_MS = 240;
export const EASE = "cubic-bezier(0.22, 1, 0.36, 1)";
/** The band along the list's top and bottom edges where a held item scrolls it, and the fastest step. */
const EDGE_PX = 36;
const SCROLL_STEP_PX = 14;
const LATE_CLICK_MS = 400;

export type Slot = { top: number; height: number };

/**
 * Where the held item lands once its top has moved by `dy`: past the middle of a neighbour, it
 * takes that neighbour's place.
 */
export function landing(slots: readonly Slot[], from: number, dy: number): number {
  const held = slots[from]!;
  let to = from;
  if (dy > 0) {
    const bottom = held.top + dy + held.height;
    while (to + 1 < slots.length && bottom > slots[to + 1]!.top + slots[to + 1]!.height / 2) to++;
  } else {
    const top = held.top + dy;
    while (to > 0 && top < slots[to - 1]!.top + slots[to - 1]!.height / 2) to--;
  }
  return to;
}

/** How far each item steps aside while the held one would land at `to`: its height and one gap. */
export function makeRoom(slots: readonly Slot[], from: number, to: number): number[] {
  const gap = slots.length > 1 ? slots[1]!.top - slots[0]!.top - slots[0]!.height : 0;
  const step = slots[from]!.height + gap;
  return slots.map((_, i) => {
    if (from < i && i <= to) return -step;
    if (to <= i && i < from) return step;
    return 0;
  });
}

/** Holds the item's offset to its own list, so it never seems to leave it. */
export function keepInside(slots: readonly Slot[], from: number, dy: number): number {
  const held = slots[from]!;
  const first = slots[0]!;
  const last = slots[slots.length - 1]!;
  return Math.min(last.top + last.height - held.top - held.height, Math.max(first.top - held.top, dy));
}

export function moved<T>(list: readonly T[], from: number, to: number): T[] {
  const next = [...list];
  const [item] = next.splice(from, 1);
  next.splice(to, 0, item!);
  return next;
}

const SLIDE = "sort-slide";

/** Ends the slides under way, which would count as part of where their items sit. */
function stopSlides(items: readonly HTMLElement[]) {
  for (const el of items) for (const a of el.getAnimations?.() ?? []) if (a.id === SLIDE) a.cancel();
}

/**
 * Notes where `items` show now; the function it returns, called once they have moved in the page,
 * slides each one from there to where it now sits. Transform only, so the compositor runs it and
 * nothing is laid out per frame.
 */
export function slideFrom(items: readonly HTMLElement[], reduced: boolean): () => Animation[] {
  if (reduced) return () => [];
  const before = items.map((el) => el.getBoundingClientRect().top);
  return () => {
    stopSlides(items);
    const animations: Animation[] = [];
    items.forEach((el, i) => {
      if (!el.isConnected || typeof el.animate !== "function") return;
      const delta = before[i]! - el.getBoundingClientRect().top;
      if (Math.abs(delta) < 0.5) return;
      animations.push(
        el.animate([{ transform: `translate3d(0, ${delta}px, 0)` }, { transform: "none" }], {
          id: SLIDE,
          duration: SETTLE_MS,
          easing: EASE,
        }),
      );
    });
    return animations;
  };
}

/** Runs `change`, which moves `items` in the page, then slides them into place. */
export function slideInto(items: readonly HTMLElement[], change: () => void, reduced: boolean): Animation[] {
  const slide = slideFrom(items, reduced);
  change();
  return slide();
}

/** Moving an element in the page drops its focus; the function it returns gives it back. */
export function keepFocus(): () => void {
  const focused = document.activeElement;
  return () => {
    if (focused instanceof HTMLElement && document.activeElement !== focused && focused.isConnected) {
      focused.focus({ preventScroll: true });
    }
  };
}

const sortables = (list: HTMLElement) =>
  [...list.children].filter((el): el is HTMLElement => el instanceof HTMLElement && el.dataset.sortId !== undefined);

/** The sortable items in `item`'s own group, its list's kind and their ids, in the order shown. */
function listOf(item: HTMLElement) {
  const list = item.parentElement;
  const kind = list?.dataset.sortList;
  if (list === null || kind === undefined) return undefined;
  const items = sortables(list).filter((el) => el.dataset.sortGroup === item.dataset.sortGroup);
  return { list, kind, group: item.dataset.sortGroup, items, ids: items.map((el) => el.dataset.sortId!) };
}

export type Reorder = (kind: string, ids: string[], moved: string) => void;

/**
 * Moves `item` one place up or down its group, as Alt+arrow does; the keyboard stays where it was.
 * False when it is already at that end.
 */
export function step(item: HTMLElement, by: -1 | 1, onReorder: Reorder, reduced: boolean): boolean {
  const found = listOf(item);
  if (found === undefined) return false;
  const from = found.items.indexOf(item);
  const to = from + by;
  if (to < 0 || to >= found.items.length) return false;
  const refocus = keepFocus();
  slideInto(found.items, () => onReorder(found.kind, moved(found.ids, from, to), found.ids[from]!), reduced);
  refocus();
  item.scrollIntoView?.({ block: "nearest" });
  return true;
}

type Drag = {
  item: HTMLElement;
  list: HTMLElement;
  kind: string;
  group: string | undefined;
  items: HTMLElement[];
  ids: string[];
  slots: Slot[];
  from: number;
  to: number;
  room: number[];
  startY: number;
  startScroll: number;
  lastY: number;
  edges: { top: number; bottom: number };
  frame: number;
};

type Gesture = {
  pointerId: number;
  x: number;
  y: number;
  handle: HTMLElement;
  timer: ReturnType<typeof setTimeout>;
  lifted: boolean;
};

/**
 * Long-press to lift, drag up or down to reorder, inside `scroller`. Items carry `data-sort-id` and
 * sit side by side in an element whose `data-sort-list` names their kind; those with a
 * `data-sort-group` stay among the ones that share it. A press starts on an
 * element marked `data-sort-handle`, never on one marked `data-sort-ignore` inside it. A short
 * press stays a click, and moving before the item lifts is a click or a scroll.
 */
export function createSortable(options: {
  scroller: HTMLElement;
  reduced(): boolean;
  onReorder: Reorder;
  onCancel?(kind: string, id: string): void;
  /** The list an item is held in, which must keep its order until this says `undefined`. */
  onHold?(list: HTMLElement | undefined): void;
}) {
  const { scroller } = options;
  let gesture: Gesture | undefined;
  let drag: Drag | undefined;

  function onPointerDown(event: PointerEvent) {
    if (gesture !== undefined || event.button !== 0 || !(event.target instanceof Element)) return;
    const handle = event.target.closest<HTMLElement>("[data-sort-handle]");
    if (handle === null || !scroller.contains(handle) || event.target.closest("[data-sort-ignore]")) return;
    gesture = {
      pointerId: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      handle,
      timer: setTimeout(lift, LONG_PRESS_MS),
      lifted: false,
    };
    window.addEventListener("pointermove", onPointerMove, true);
    window.addEventListener("pointerup", onPointerUp, true);
    window.addEventListener("pointercancel", onPointerCancel, true);
    window.addEventListener("contextmenu", onContextMenu, true);
    window.addEventListener("blur", onBlur);
    scroller.addEventListener("scroll", onScroll);
    // A touch must be able to stop the list scrolling once the item is held, which only a
    // listener there from the start of the touch can do.
    if (event.pointerType === "touch") document.addEventListener("touchmove", onTouchMove, { passive: false });
  }

  function lift() {
    const g = gesture!;
    const item = g.handle.closest<HTMLElement>("[data-sort-id]");
    const found = item === null ? undefined : listOf(item);
    if (item === null || found === undefined) return end();
    g.lifted = true;
    stopSlides(sortables(found.list));
    const scroll = scroller.scrollTop;
    const box = scroller.getBoundingClientRect();
    const slots = found.items.map((el) => {
      const rect = el.getBoundingClientRect();
      return { top: rect.top + scroll, height: rect.height };
    });
    const from = found.items.indexOf(item);
    drag = {
      item,
      ...found,
      slots,
      from,
      to: from,
      room: slots.map(() => 0),
      startY: g.y,
      startScroll: scroll,
      lastY: g.y,
      edges: { top: box.top, bottom: box.bottom },
      frame: 0,
    };
    item.dataset.held = "";
    found.list.dataset.sorting = "";
    scroller.dataset.dragging = "";
    try {
      g.handle.setPointerCapture(g.pointerId);
    } catch {
      // A pointer that is already gone ends the gesture through pointercancel.
    }
    window.addEventListener("keydown", onKeyDown, true);
    options.onHold?.(found.list);
  }

  function follow(clientY: number) {
    const d = drag!;
    d.lastY = clientY;
    const dy = keepInside(d.slots, d.from, clientY - d.startY + scroller.scrollTop - d.startScroll);
    d.item.style.transform = `translate3d(0, ${dy}px, 0)`;
    const to = landing(d.slots, d.from, dy);
    if (to !== d.to) {
      d.to = to;
      const room = makeRoom(d.slots, d.from, to);
      d.items.forEach((el, i) => {
        if (i === d.from || room[i] === d.room[i]) return;
        el.style.transform = room[i] === 0 ? "" : `translate3d(0, ${room[i]}px, 0)`;
      });
      d.room = room;
    }
    edgeScroll();
  }

  function edgeScroll() {
    const d = drag!;
    const into = (distance: number) => Math.min(1, Math.max(0, 1 - distance / EDGE_PX));
    const speed = into(d.edges.bottom - d.lastY) - into(d.lastY - d.edges.top);
    if (speed === 0 || d.frame !== 0) return;
    d.frame = requestAnimationFrame(() => {
      d.frame = 0;
      if (drag !== d) return;
      const before = scroller.scrollTop;
      scroller.scrollTop = before + speed * SCROLL_STEP_PX;
      if (scroller.scrollTop !== before) follow(d.lastY);
    });
  }

  /**
   * Lands the held item: in its new place on a drop, back where it was on a cancel. An item that
   * joined another group meanwhile has its place there already, so it is left out of the order.
   */
  function settle(drop: boolean) {
    const d = drag;
    if (d === undefined) return;
    drag = undefined;
    cancelAnimationFrame(d.frame);
    window.removeEventListener("keydown", onKeyDown, true);
    const left = new Set(d.ids.filter((_, i) => d.items[i]!.dataset.sortGroup !== d.group));
    const dropped = drop && !left.has(d.ids[d.from]!);
    const order =
      dropped && d.to !== d.from ? moved(d.ids, d.from, d.to).filter((id) => !left.has(id)) : undefined;
    delete d.item.dataset.held;
    d.item.dataset.settling = "";
    const landed = slideInto(
      sortables(d.list),
      () => {
        delete d.list.dataset.sorting;
        for (const el of d.items) el.style.transform = "";
        if (order !== undefined) options.onReorder(d.kind, order, d.ids[d.from]!);
        options.onHold?.(undefined);
      },
      options.reduced(),
    );
    const done = () => {
      delete d.item.dataset.settling;
      if (drag === undefined) delete scroller.dataset.dragging;
    };
    if (landed.length === 0) done();
    else void Promise.all(landed.map((a) => a.finished)).then(done, done);
    if (!dropped) options.onCancel?.(d.kind, d.ids[d.from]!);
  }

  function end() {
    const g = gesture;
    if (g === undefined) return;
    gesture = undefined;
    clearTimeout(g.timer);
    window.removeEventListener("pointermove", onPointerMove, true);
    window.removeEventListener("pointerup", onPointerUp, true);
    window.removeEventListener("pointercancel", onPointerCancel, true);
    window.removeEventListener("contextmenu", onContextMenu, true);
    window.removeEventListener("blur", onBlur);
    scroller.removeEventListener("scroll", onScroll);
    document.removeEventListener("touchmove", onTouchMove);
  }

  const ours = (event: PointerEvent) => event.pointerId === gesture?.pointerId;

  function onPointerMove(event: PointerEvent) {
    if (!ours(event)) return;
    if (drag !== undefined) return follow(event.clientY);
    const g = gesture!;
    if (!g.lifted && Math.hypot(event.clientX - g.x, event.clientY - g.y) > SLOP_PX) end();
  }

  function onPointerUp(event: PointerEvent) {
    if (!ours(event)) return;
    const lifted = gesture!.lifted;
    settle(true);
    end();
    // The press that lifted an item is not also a click on it.
    if (lifted) swallowClick();
  }

  function onPointerCancel(event: PointerEvent) {
    if (!ours(event)) return;
    settle(false);
    end();
  }

  function onBlur() {
    settle(false);
    end();
  }

  // Scrolling the list before the item lifts was the point of the gesture; once it is held, the
  // item stays under the pointer as the list scrolls, by the wheel or at the edges.
  function onScroll() {
    if (drag !== undefined) follow(drag.lastY);
    else if (!gesture?.lifted) end();
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    settle(false);
  }

  // Windows opens the context menu for a touch held still, which would land on the lifted item.
  function onContextMenu(event: Event) {
    if (!gesture?.lifted) return;
    event.preventDefault();
    event.stopPropagation();
  }

  function onTouchMove(event: TouchEvent) {
    if (gesture?.lifted) event.preventDefault();
  }

  scroller.addEventListener("pointerdown", onPointerDown);
  return {
    dragging: () => drag !== undefined,
    dispose() {
      settle(false);
      end();
      scroller.removeEventListener("pointerdown", onPointerDown);
    },
  };
}

/**
 * Swallows the click that follows a lift. A touch's click can come well after the release, so it
 * waits for the first click, the next press or `LATE_CLICK_MS`, whichever comes first.
 */
function swallowClick() {
  const stop = () => {
    clearTimeout(timer);
    window.removeEventListener("click", swallow, true);
    window.removeEventListener("pointerdown", stop, true);
  };
  const swallow = (event: Event) => {
    event.preventDefault();
    event.stopPropagation();
    stop();
  };
  window.addEventListener("click", swallow, true);
  window.addEventListener("pointerdown", stop, true);
  const timer = setTimeout(stop, LATE_CLICK_MS);
}
