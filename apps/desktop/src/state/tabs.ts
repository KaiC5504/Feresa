import { createSignal } from "solid-js";
import type { Terminal } from "../protocol/Terminal";
import type { Thread } from "../protocol/Thread";

export type TabRef = { kind: "chat"; id: string } | { kind: "terminal"; id: string } | { kind: "diff"; path: string };

export function tabKey(tab: TabRef): string {
  return tab.kind === "diff" ? `diff:${tab.path}` : `${tab.kind}:${tab.id}`;
}

export function parseTabKey(key: string): TabRef | undefined {
  const colon = key.indexOf(":");
  const kind = key.slice(0, colon);
  const rest = key.slice(colon + 1);
  if (colon < 0 || rest === "") return undefined;
  if (kind === "chat" || kind === "terminal") return { kind, id: rest };
  if (kind === "diff") return { kind, path: rest };
  return undefined;
}

export const sameTab = (a: TabRef | undefined, b: TabRef | undefined) =>
  a !== undefined && b !== undefined && tabKey(a) === tabKey(b);

/** One session's tabs as remembered: the front tab's key, the closed chats' keys and the open diffs' paths. */
export type TabEntry = { front?: string; closed: string[]; diffs: string[] };
type TabMemory = Record<string, TabEntry>;

const TABS_KEY = "feresa.tabs";

const isText = (value: unknown): value is string => typeof value === "string";
/** Earlier builds kept bare chat ids. */
const asKey = (value: string) => (parseTabKey(value) === undefined ? `chat:${value}` : value);

/** Only well-formed entries are kept: a damaged one only costs which tabs were open, so it is dropped. */
export function readTabMemory(): TabMemory {
  let saved: unknown;
  try {
    saved = JSON.parse(localStorage.getItem(TABS_KEY) ?? "{}");
  } catch {
    return {};
  }
  if (saved === null || typeof saved !== "object" || Array.isArray(saved)) return {};
  const memory: TabMemory = {};
  for (const [sessionId, entry] of Object.entries(saved)) {
    if (entry === null || typeof entry !== "object") continue;
    const { front, closed, diffs } = entry as { front?: unknown; closed?: unknown; diffs?: unknown };
    if (!Array.isArray(closed) || !closed.every(isText)) continue;
    const paths = Array.isArray(diffs) ? diffs.filter(isText) : [];
    memory[sessionId] = { closed: closed.map(asKey), diffs: paths };
    if (isText(front)) memory[sessionId].front = asKey(front);
  }
  return memory;
}

/** Chats and terminals by when they were made, then diffs in the order they were opened. */
export function orderTabs(chats: Thread[], terminals: Terminal[], entry: TabEntry | undefined): TabRef[] {
  const closed = new Set(entry?.closed ?? []);
  const made: { ref: TabRef; at: number }[] = [
    ...chats
      .filter((t) => !closed.has(`chat:${t.id}`))
      .map((t) => ({ ref: { kind: "chat", id: t.id } as const, at: t.created_ms })),
    ...terminals.map((t) => ({ ref: { kind: "terminal", id: t.id } as const, at: t.created_ms })),
  ];
  made.sort((a, b) => a.at - b.at);
  return [...made.map((m) => m.ref), ...(entry?.diffs ?? []).map((path): TabRef => ({ kind: "diff", path }))];
}

/** The tab that takes the front when `closing` goes: the one after it, else the one before. */
export function nextFront(tabs: TabRef[], closing: TabRef, front: TabRef | undefined): TabRef | undefined {
  if (!sameTab(closing, front)) return front;
  const at = tabs.findIndex((t) => sameTab(t, closing));
  return tabs[at + 1] ?? tabs[at - 1];
}

/** Which tabs each session has open, kept in localStorage. */
export function createTabMemory() {
  const [memory, setMemory] = createSignal<TabMemory>(readTabMemory());

  function save(next: TabMemory) {
    localStorage.setItem(TABS_KEY, JSON.stringify(next));
    return next;
  }

  function remember(sessionId: string, change: (entry: TabEntry) => TabEntry) {
    setMemory((all) => save({ ...all, [sessionId]: change(all[sessionId] ?? { closed: [], diffs: [] }) }));
  }

  return {
    entry: (sessionId: string): TabEntry | undefined => memory()[sessionId],
    setFront(sessionId: string, front: TabRef | undefined) {
      remember(sessionId, (entry) => ({ ...entry, front: front === undefined ? undefined : tabKey(front) }));
    },
    /** Puts `tab` in front, reopening it if it is a closed chat or adding it if it is a new diff. */
    show(sessionId: string, tab: TabRef) {
      const key = tabKey(tab);
      remember(sessionId, (entry) => ({
        front: key,
        closed: entry.closed.filter((k) => k !== key),
        diffs: tab.kind === "diff" && !entry.diffs.includes(tab.path) ? [...entry.diffs, tab.path] : entry.diffs,
      }));
    },
    hide(sessionId: string, tab: TabRef, front: TabRef | undefined) {
      const key = tabKey(tab);
      remember(sessionId, (entry) => ({
        front: front === undefined ? undefined : tabKey(front),
        closed: tab.kind === "chat" ? [...entry.closed.filter((k) => k !== key), key] : entry.closed,
        diffs: tab.kind === "diff" ? entry.diffs.filter((p) => p !== tab.path) : entry.diffs,
      }));
    },
    dropSession(sessionId: string) {
      setMemory((all) => {
        const { [sessionId]: _, ...rest } = all;
        return save(rest);
      });
    },
  };
}
