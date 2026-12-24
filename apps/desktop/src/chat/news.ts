import { type Accessor, createComputed, createContext, createSignal, on, onCleanup, untrack } from "solid-js";
import type { ReadMark } from "../protocol/ReadMark";
import { prefersReducedMotion } from "../shell/panelMotion";
import { GOING_MS } from "./stardust";
import type { ThreadStore } from "./threadStore";

/** Something the agent said that is finished: the last text of one of its turns. */
export type Said = { id: string; at: number };

/** `going` is a mark on its way out. */
export type NewState = "new" | "going";

/**
 * Whether the owner has this chat in front of them and is there. Tracked, it runs again whenever they
 * come back to it.
 */
export const PresenceContext = createContext<(threadId: string) => boolean>(() => true);

const isRead = (mark: ReadMark, { id, at }: Said) => at <= mark.to_ms || (mark.after?.includes(id) ?? false);

/** `more` added to what is read; the core does the same. */
export function addRead(mark: ReadMark, more: ReadMark): ReadMark {
  if (more.to_ms > mark.to_ms) return more;
  const known = mark.after ?? [];
  return { to_ms: mark.to_ms, after: [...known, ...(more.after ?? []).filter((id) => !known.includes(id))] };
}

/**
 * Which of what the agent said is new to the owner. New is what they had not read when they came to
 * the chat, and what was finished since without them seeing it come in; it stays so while they read,
 * until they write back or come again.
 */
export function createNews(store: Pick<ThreadStore, "read" | "markRead">, present: Accessor<boolean>) {
  /** What was read when the owner came. */
  const [base, setBase] = createSignal<ReadMark>();
  const [came, setCame] = createSignal<ReadonlySet<string>>(new Set());
  const [going, setGoing] = createSignal<ReadonlySet<string>>(new Set());
  /** What is read by now, as far as this window knows. */
  let mark: ReadMark | undefined;

  createComputed(
    on(store.read, (read) => {
      if (read === undefined) return;
      const further = mark === undefined || read.to_ms > mark.to_ms;
      mark = mark === undefined ? read : addRead(mark, read);
      // Read elsewhere, or the owner wrote back: what this window reads is in `mark` before the core has it.
      if (further) setBase(mark);
    }),
  );
  createComputed(
    on(present, (here) => {
      if (here && mark !== undefined) setBase(mark);
    }),
  );

  const timers = new Set<ReturnType<typeof setTimeout>>();
  onCleanup(() => timers.forEach(clearTimeout));

  return {
    base,
    stateOf(said: Said): NewState | undefined {
      const from = base();
      if (from === undefined) return undefined;
      if (!isRead(from, said) && !came().has(said.id)) return "new";
      return going().has(said.id) ? "going" : undefined;
    },
    /** What the owner watched come in is read, and never marked. */
    watched(ids: string[]) {
      setCame((now) => new Set([...now, ...ids]));
    },
    leave(ids: string[]) {
      if (ids.length === 0 || prefersReducedMotion()) return;
      setGoing((now) => new Set([...now, ...ids]));
      const timer = setTimeout(() => {
        timers.delete(timer);
        setGoing((now) => new Set([...now].filter((id) => !ids.includes(id))));
      }, GOING_MS);
      timers.add(timer);
    },
    unread: (said: Said[]) => (mark === undefined ? [] : said.filter((one) => !isRead(mark!, one))),
    /** `seen` are read now; `said` is all that is loaded, oldest first, and `whole` whether nothing unread comes before it. */
    read(seen: Said[], said: Said[], whole: boolean) {
      if (mark === undefined || seen.length === 0) return;
      const now = new Set(seen.map((one) => one.id));
      const read = (one: Said) => now.has(one.id) || isRead(mark!, one);
      const first = said.findIndex((one) => !read(one));
      const before = !whole ? [] : first === -1 ? said : said.slice(0, first);
      const to_ms = Math.max(mark.to_ms, ...before.map((one) => one.at));
      const after = said.filter((one) => one.at > to_ms && read(one)).map((one) => one.id);
      mark = after.length === 0 ? { to_ms } : { to_ms, after };
      store.markRead(mark);
    },
  };
}

export type News = ReturnType<typeof createNews>;

/** Calls `arrived` with what was finished after everything there was before, not with older ones loaded later. */
export function onFinished(said: Accessor<Said[]>, ready: Accessor<boolean>, arrived: (ids: string[]) => void) {
  let latest: number | undefined;
  createComputed(() => {
    const now = said();
    if (!ready()) return;
    const before = latest;
    latest = Math.max(before ?? 0, ...now.map((one) => one.at));
    if (before === undefined) return;
    const ids = now.filter((one) => one.at > before).map((one) => one.id);
    if (ids.length > 0) untrack(() => arrived(ids));
  });
}
