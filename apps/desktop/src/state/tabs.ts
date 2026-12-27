import { createSignal } from "solid-js";
import type { PageSound } from "../browser/shell";
import type { AppKind } from "../protocol/AppKind";
import type { Terminal } from "../protocol/Terminal";
import type { Thread } from "../protocol/Thread";

export type TabRef =
  | { kind: "chat"; id: string }
  | { kind: "terminal"; id: string }
  | { kind: "page"; id: string }
  /** The session's own, whichever simulator is in it. */
  | { kind: "simulator"; id: string }
  /** The session's own, whichever device's screen is in it. */
  | { kind: "screen"; id: string }
  /** The session's own, whichever other app's window is in it. */
  | { kind: "app"; id: string }
  /** An SSH host on the way; its terminal takes the place. */
  | { kind: "host"; id: string }
  /** One agent's work, by the item it has in the chat that started it. */
  | { kind: "agent"; thread: string; id: string }
  | { kind: "diff"; path: string }
  /** The path is from the session's folder. */
  | { kind: "file"; path: string };

export function tabKey(tab: TabRef): string {
  if (tab.kind === "agent") return `agent:${tab.thread}:${tab.id}`;
  return tab.kind === "diff" || tab.kind === "file" ? `${tab.kind}:${tab.path}` : `${tab.kind}:${tab.id}`;
}

export function parseTabKey(key: string): TabRef | undefined {
  const colon = key.indexOf(":");
  const kind = key.slice(0, colon);
  const rest = key.slice(colon + 1);
  if (colon < 0 || rest === "") return undefined;
  if (kind === "chat" || kind === "terminal" || kind === "page" || kind === "simulator" || kind === "screen" || kind === "app" || kind === "host") return { kind, id: rest };
  if (kind === "diff" || kind === "file") return { kind, path: rest };
  const between = rest.indexOf(":");
  if (kind === "agent" && between > 0 && between < rest.length - 1)
    return { kind, thread: rest.slice(0, between), id: rest.slice(between + 1) };
  return undefined;
}

export const sameTab = (a: TabRef | undefined, b: TabRef | undefined) =>
  a !== undefined && b !== undefined && tabKey(a) === tabKey(b);

/**
 * A web page as remembered; a new page has no address. `after` is the key of the tab it stands
 * behind: without one it stands first, and behind a tab that is gone, last. Without `sound` it is as loud as its page.
 */
export type PageEntry = { id: string; url: string; title: string; after?: string; sound?: PageSound };

/** An agent's tab as remembered; its chat may not be loaded when the strip needs the name. */
export type AgentEntry = { thread: string; id: string; name: string };

/** What a chat asked the owner to do in a file it opened. */
export type FileNote = { thread: string; line?: number; message: string };
export type FileEntry = { path: string; note?: FileNote };

/**
 * One session's tabs as remembered: the front tab's key, the closed chats' keys, the open diffs' paths, the open files,
 * the pages, the open agents, whether it has a Simulator tab, the device whose screen its Screen tab shows, and the app its App tab is for.
 */
export type TabEntry = {
  front?: string;
  closed: string[];
  diffs: string[];
  files: FileEntry[];
  pages: PageEntry[];
  agents?: AgentEntry[];
  simulator?: boolean;
  screen?: string;
  app?: AppKind;
};
type TabMemory = Record<string, TabEntry>;

const TABS_KEY = "feresa.tabs";

/** The core's limits for the same words: a page picks its own address and title. */
const MAX_URL_BYTES = 4096;
const MAX_TITLE_CHARS = 300;

const isText = (value: unknown): value is string => typeof value === "string";
/** Earlier builds kept bare chat ids. */
const asKey = (value: string) => (parseTabKey(value) === undefined ? `chat:${value}` : value);

function asPage(value: unknown): PageEntry | undefined {
  if (value === null || typeof value !== "object") return undefined;
  const { id, url, title, after, sound } = value as Record<string, unknown>;
  if (!isText(id) || id === "" || !isText(url) || !isText(title)) return undefined;
  if (after !== undefined && !isText(after)) return undefined;
  const kept = asSound(sound);
  return { id, url, title, ...(after === undefined ? {} : { after }), ...(kept === undefined ? {} : { sound: kept }) };
}

function asSound(value: unknown): PageSound | undefined {
  if (value === null || typeof value !== "object") return undefined;
  const { muted, volume } = value as Record<string, unknown>;
  if (typeof muted !== "boolean" || typeof volume !== "number" || !(volume >= 0 && volume <= 100)) return undefined;
  return { muted, volume };
}

function asAgent(value: unknown): AgentEntry | undefined {
  if (value === null || typeof value !== "object") return undefined;
  const { thread, id, name } = value as Record<string, unknown>;
  return isText(thread) && thread !== "" && isText(id) && id !== "" && isText(name) ? { thread, id, name } : undefined;
}

const agentRef = ({ thread, id }: AgentEntry): TabRef => ({ kind: "agent", thread, id });

function asFile(value: unknown): FileEntry | undefined {
  if (value === null || typeof value !== "object") return undefined;
  const { path, note } = value as Record<string, unknown>;
  if (!isText(path) || path === "") return undefined;
  if (note === null || typeof note !== "object") return { path };
  const { thread, line, message } = note as Record<string, unknown>;
  if (!isText(thread) || !isText(message)) return { path };
  return { path, note: { thread, message, ...(typeof line === "number" ? { line } : {}) } };
}

/** An address over the limit leads nowhere once cut, so its tab comes back as a new page. */
function toSave(page: PageEntry): PageEntry {
  if (new TextEncoder().encode(page.url).length > MAX_URL_BYTES) return { ...page, url: "", title: "" };
  // Cut by whole characters, of which each is one or two units long.
  return { ...page, title: [...page.title.slice(0, 2 * MAX_TITLE_CHARS)].slice(0, MAX_TITLE_CHARS).join("") };
}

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
    const { front, closed, diffs, files, pages, agents, simulator, screen, app } = entry as Record<string, unknown>;
    if (!Array.isArray(closed) || !closed.every(isText)) continue;
    const paths = Array.isArray(diffs) ? diffs.filter(isText) : [];
    const kept = Array.isArray(pages) ? pages.map(asPage).filter((page) => page !== undefined) : [];
    const open = Array.isArray(files) ? files.map(asFile).filter((file) => file !== undefined) : [];
    memory[sessionId] = { closed: closed.map(asKey), diffs: paths, files: open, pages: kept };
    if (isText(front)) memory[sessionId].front = asKey(front);
    if (simulator === true) memory[sessionId].simulator = true;
    if (isText(screen) && screen !== "") memory[sessionId].screen = screen;
    if (app === "godot") memory[sessionId].app = app;
    const opened = Array.isArray(agents) ? agents.map(asAgent).filter((agent) => agent !== undefined) : [];
    if (opened.length > 0) memory[sessionId].agents = opened;
  }
  return memory;
}

/**
 * Chats and terminals by when they were made, each chat with its open agents after it, then diffs and then files in
 * the order they were opened, then the simulator, the screen and the app, each with the pages behind it.
 */
export function orderTabs(sessionId: string, chats: Thread[], terminals: Terminal[], entry: TabEntry | undefined): TabRef[] {
  const closed = new Set(entry?.closed ?? []);
  const pages = entry?.pages ?? [];
  const made: { ref: TabRef; at: number }[] = [
    ...chats.map((t) => ({ ref: { kind: "chat", id: t.id } as const, at: t.created_ms })),
    ...terminals.map((t) => ({ ref: { kind: "terminal", id: t.id } as const, at: t.created_ms })),
  ];
  made.sort((a, b) => a.at - b.at);

  const order: TabRef[] = [];
  const placed = new Set<string>();
  const placeBehind = (key: string | undefined) => pages.filter((page) => page.after === key).forEach(place);
  const place = (page: PageEntry) => {
    if (placed.has(page.id)) return;
    placed.add(page.id);
    const ref: TabRef = { kind: "page", id: page.id };
    order.push(ref);
    placeBehind(tabKey(ref));
  };

  placeBehind(undefined);
  const diffs = (entry?.diffs ?? []).map((path): TabRef => ({ kind: "diff", path }));
  const files = (entry?.files ?? []).map(({ path }): TabRef => ({ kind: "file", path }));
  const simulator: TabRef[] = entry?.simulator ? [{ kind: "simulator", id: sessionId }] : [];
  const screen: TabRef[] = entry?.screen === undefined ? [] : [{ kind: "screen", id: sessionId }];
  const app: TabRef[] = entry?.app === undefined ? [] : [{ kind: "app", id: sessionId }];
  for (const ref of [...made.map((m) => m.ref), ...diffs, ...files, ...simulator, ...screen, ...app]) {
    // A closed chat still holds the place of the pages behind it.
    if (!closed.has(tabKey(ref))) order.push(ref);
    const agents = ref.kind === "chat" ? (entry?.agents ?? []).filter((agent) => agent.thread === ref.id) : [];
    for (const agent of agents.map(agentRef)) {
      order.push(agent);
      placeBehind(tabKey(agent));
    }
    placeBehind(tabKey(ref));
  }
  pages.forEach(place);
  return order;
}

/** The pages left when `closing` goes: those behind it stay where they are, now behind `before`. */
function pagesWithout(pages: PageEntry[], closing: TabRef, before: TabRef | undefined): PageEntry[] {
  if (closing.kind === "chat") return pages;
  const key = tabKey(closing);
  const behind = (page: PageEntry) => page.after === key;
  const move = ({ after: _, ...page }: PageEntry): PageEntry =>
    before === undefined ? page : { ...page, after: tabKey(before) };
  if (closing.kind !== "page") return pages.map((page) => (behind(page) ? move(page) : page));
  // They take its slot in the list too, which orders the pages behind one tab.
  return pages.flatMap((page) =>
    page.id === closing.id ? pages.filter(behind).map(move) : behind(page) ? [] : [page],
  );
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
  /** The pages opened behind the tab they came from, which queue up after it in the order they were opened. */
  const openedBehind = new Set<string>();

  function save(next: TabMemory) {
    const saved = Object.entries(next).map(([id, entry]) => [id, { ...entry, pages: entry.pages.map(toSave) }]);
    try {
      localStorage.setItem(TABS_KEY, JSON.stringify(Object.fromEntries(saved)));
    } catch {
      // A full or blocked storage only forgets the tabs for the next start.
    }
    return next;
  }

  function remember(sessionId: string, change: (entry: TabEntry) => TabEntry) {
    setMemory((all) => save({ ...all, [sessionId]: change(all[sessionId] ?? { closed: [], diffs: [], files: [], pages: [] }) }));
  }

  return {
    entry: (sessionId: string): TabEntry | undefined => memory()[sessionId],
    setFront(sessionId: string, front: TabRef | undefined) {
      remember(sessionId, (entry) => ({ ...entry, front: front === undefined ? undefined : tabKey(front) }));
    },
    /** Puts `tab` in front, reopening it if it is a closed chat or adding it if it is a new diff or simulator. */
    show(sessionId: string, tab: TabRef) {
      const key = tabKey(tab);
      remember(sessionId, (entry) => ({
        ...entry,
        front: key,
        closed: entry.closed.filter((k) => k !== key),
        diffs: tab.kind === "diff" && !entry.diffs.includes(tab.path) ? [...entry.diffs, tab.path] : entry.diffs,
        simulator: entry.simulator || tab.kind === "simulator" || undefined,
      }));
    },
    /** Puts the agent's tab in front, adding it when it is not open. */
    showAgent(sessionId: string, agent: AgentEntry) {
      const key = tabKey(agentRef(agent));
      remember(sessionId, (entry) => {
        const others = entry.agents ?? [];
        const open = others.some((other) => tabKey(agentRef(other)) === key);
        return { ...entry, front: key, agents: open ? others : [...others, agent] };
      });
    },
    /** Adds the file's tab where it has none; a new `note` takes the place of the one it had. */
    addFile(sessionId: string, path: string, note: FileNote | undefined, inFront: boolean) {
      remember(sessionId, (entry) => {
        const open = entry.files.some((file) => file.path === path);
        const added = note === undefined ? { path } : { path, note };
        return {
          ...entry,
          front: inFront ? tabKey({ kind: "file", path }) : entry.front,
          files: !open
            ? [...entry.files, added]
            : note === undefined
              ? entry.files
              : entry.files.map((file) => (file.path === path ? added : file)),
        };
      });
    },
    dropNote(sessionId: string, path: string) {
      remember(sessionId, (entry) => ({
        ...entry,
        files: entry.files.map((file) => (file.path === path ? { path } : file)),
      }));
    },
    addSimulator(sessionId: string) {
      remember(sessionId, (entry) => ({ ...entry, simulator: true }));
    },
    /** Adds the Screen tab, or puts another device in it. */
    addScreen(sessionId: string, deviceId: string) {
      remember(sessionId, (entry) => ({ ...entry, screen: deviceId }));
    },
    addApp(sessionId: string, app: AppKind) {
      remember(sessionId, (entry) => ({ ...entry, app }));
    },
    /** The devices whose screens these sessions show. */
    screens: (sessionIds: string[]) => [...new Set(sessionIds.flatMap((id) => memory()[id]?.screen ?? []))],
    /** `front` takes the front; `before` is the tab just before `tab` in the strip. */
    hide(sessionId: string, tab: TabRef, front: TabRef | undefined, before: TabRef | undefined) {
      const key = tabKey(tab);
      remember(sessionId, (entry) => ({
        front: front === undefined ? undefined : tabKey(front),
        closed: tab.kind === "chat" ? [...entry.closed.filter((k) => k !== key), key] : entry.closed,
        diffs: tab.kind === "diff" ? entry.diffs.filter((p) => p !== tab.path) : entry.diffs,
        files: tab.kind === "file" ? entry.files.filter((file) => file.path !== tab.path) : entry.files,
        pages: pagesWithout(entry.pages, tab, before),
        agents: entry.agents?.filter((agent) => tabKey(agentRef(agent)) !== key),
        simulator: (entry.simulator && tab.kind !== "simulator") || undefined,
        screen: tab.kind === "screen" ? undefined : entry.screen,
        app: tab.kind === "app" ? undefined : entry.app,
      }));
    },
    page(id: string): (PageEntry & { sessionId: string }) | undefined {
      for (const [sessionId, entry] of Object.entries(memory())) {
        const page = entry.pages.find((p) => p.id === id);
        if (page !== undefined) return { ...page, sessionId };
      }
      return undefined;
    },
    /**
     * Adds a page right after the tab it stands behind, ahead of any page already there; one not put
     * in front goes after those opened behind that tab before it.
     */
    addPage(sessionId: string, page: PageEntry, inFront: boolean) {
      if (!inFront) openedBehind.add(page.id);
      remember(sessionId, (entry) => {
        const besides = (other: PageEntry) => other.after === page.after;
        const last = inFront ? -1 : entry.pages.findLastIndex((other) => besides(other) && openedBehind.has(other.id));
        const next = entry.pages.findIndex(besides);
        const at = last >= 0 ? last + 1 : next < 0 ? entry.pages.length : next;
        return {
          ...entry,
          front: inFront ? tabKey({ kind: "page", id: page.id }) : entry.front,
          pages: [...entry.pages.slice(0, at), page, ...entry.pages.slice(at)],
        };
      });
    },
    setPage(sessionId: string, id: string, change: Partial<Pick<PageEntry, "url" | "title" | "sound">>) {
      remember(sessionId, (entry) => ({
        ...entry,
        pages: entry.pages.map((page) => (page.id === id ? { ...page, ...change } : page)),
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
