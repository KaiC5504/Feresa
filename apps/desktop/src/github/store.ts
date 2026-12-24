import { batch, createSignal, untrack } from "solid-js";
import type { Connection } from "../client/connection";
import type { FileDiff } from "../protocol/FileDiff";
import type { GithubComment } from "../protocol/GithubComment";
import type { GithubCounts } from "../protocol/GithubCounts";
import type { GithubCreateIssueParams } from "../protocol/GithubCreateIssueParams";
import type { GithubCreatePrParams } from "../protocol/GithubCreatePrParams";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubMeta } from "../protocol/GithubMeta";
import type { GithubPull } from "../protocol/GithubPull";
import type { GithubStatus } from "../protocol/GithubStatus";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { PrPreview } from "../protocol/PrPreview";
import { messageOf, type StartFailure } from "../state/app";
import { linkOf, numbersWords } from "./links";

const STARTING_ALREADY = "Another start in this project is still under way.";

/** Something asked of the core; `value` stays from the last answer while it is asked again or fails. */
export type Load<T> = { state: "loading" | "ready" | "failed"; value?: T; message?: string };

/**
 * `labels` are names of the project's labels; an item shows only when it has every one of them.
 * `priorityFirst` puts the items by their priority label, rather than the newest first.
 */
export type ListFilter = { closed: boolean; query: string; labels: string[]; priorityFirst: boolean };

export type List = {
  state: "loading" | "ready" | "failed";
  items: GithubSummary[];
  total: number;
  cursor?: string;
  message?: string;
  /** What it holds was a real answer once, from GitHub or the core's kept copy, though maybe not fresh. */
  known?: boolean;
  /** The next page on its way, or why it did not come. */
  more?: { state: "loading" } | { state: "failed"; message: string };
};

/** An item fetched this recently is shown as it is when opened, without asking GitHub again. */
const FRESH_FOR_MS = 30_000;
/** Items fetched ahead of being opened, at most this many at a time. */
const AHEAD_AT_ONCE = 2;
/** The top rows of a list fetched ahead once it loads. */
const AHEAD_ROWS = 5;
/** A pull request fetched ahead has its files fetched too when it changes at most this many; more run to megabytes. */
const AHEAD_FILES_AT_MOST = 50;
/** How long "Started 3 sessions" stays; github.css fades it out over its last 360 ms. */
const SAID_MS = 2400;

type Ticks = { projectId: string; issues: GithubSummary[] };
/** The last word on a start from the ticked issues. */
export type Said = { text: string; problem: boolean };

/** One line per reason: `#3 and #4 did not start: …`. */
function failureWords(failed: StartFailure[]): string {
  const byMessage = new Map<string, number[]>();
  for (const { link, message } of failed) byMessage.set(message, [...(byMessage.get(message) ?? []), link.number]);
  return [...byMessage].map(([message, numbers]) => `${numbersWords(numbers)} did not start: ${message}`).join("\n");
}

/**
 * `fresh`, with every part that equals the same part of `old` replaced by `old`'s own object, so a
 * fresh copy swapped in for an older one leaves unchanged rows, comments and pictures where they are.
 */
export function keepSame<T>(old: unknown, fresh: T): T {
  if (old === undefined || old === fresh || typeof fresh !== "object" || fresh === null) return fresh;
  if (typeof old !== "object" || old === null || Array.isArray(old) !== Array.isArray(fresh)) return fresh;
  if (Array.isArray(fresh)) {
    const before = old as unknown[];
    const byText = new Map(before.map((part) => [JSON.stringify(part), part]));
    const after = fresh.map((part, i) => byText.get(JSON.stringify(part)) ?? keepSame(before[i], part));
    return (after.length === before.length && after.every((part, i) => part === before[i]) ? old : after) as T;
  }
  const before = old as Record<string, unknown>;
  const after: Record<string, unknown> = {};
  let same = Object.keys(before).length === Object.keys(fresh).length;
  for (const [name, part] of Object.entries(fresh)) {
    after[name] = keepSame(before[name], part);
    if (after[name] !== before[name]) same = false;
  }
  return (same ? old : after) as T;
}

function cache<T>() {
  const [all, setAll] = createSignal<Record<string, Load<T>>>({});
  const asks = new Map<string, number>();
  const pending = new Set<string>();
  const fetched = new Map<string, number>();
  const set = (key: string, load: Load<T>) => setAll((now) => ({ ...now, [key]: load }));
  return {
    get: (key: string): Load<T> | undefined => all()[key],
    pending: (key: string) => pending.has(key),
    /** Whether a fresh answer for `key` came within `ms`. */
    freshWithin: (key: string, ms: number) => Date.now() - (fetched.get(key) ?? -Infinity) < ms,
    /** Changes the value kept for `key`, if there is one. */
    update(key: string, change: (value: T) => T) {
      const now = all()[key];
      if (now?.value !== undefined) set(key, { ...now, value: change(now.value) });
    },
    /** Asks again; only the newest answer for a key is kept. Settles once it is answered. */
    load(key: string, ask: () => Promise<T>): Promise<void> {
      const mine = (asks.get(key) ?? 0) + 1;
      asks.set(key, mine);
      pending.add(key);
      const before = all()[key]?.value;
      set(key, { state: "loading", value: before });
      return ask().then(
        (value) => {
          if (asks.get(key) !== mine) return;
          pending.delete(key);
          fetched.set(key, Date.now());
          set(key, { state: "ready", value: keepSame(all()[key]?.value, value) });
        },
        (error: unknown) => {
          if (asks.get(key) !== mine) return;
          pending.delete(key);
          set(key, { state: "failed", value: all()[key]?.value, message: messageOf(error) });
        },
      );
    },
    /**
     * Shows the core's copy of an earlier answer while the fresh one is on its way, when nothing
     * shows yet; it stays `loading`, since it is not fresh.
     */
    showKept(key: string, askKept: () => Promise<T>) {
      if (all()[key]?.value !== undefined) return;
      const mine = asks.get(key);
      askKept().then(
        (value) => {
          if (asks.get(key) === mine && pending.has(key) && all()[key]?.value === undefined) set(key, { state: "loading", value });
        },
        () => {},
      );
    },
  };
}

const listKey = (projectId: string, kind: GithubKind, filter: ListFilter) =>
  [projectId, kind, filter.closed, filter.priorityFirst, filter.query, ...filter.labels].join("\n");
/** The filter's labels and words as one GitHub search. */
const searchOf = (filter: ListFilter) =>
  [...filter.labels.map((name) => `label:"${name}"`), filter.query.trim()].join(" ").trim();
const pairKey = (projectId: string, kind: GithubKind) => `${projectId}\n${kind}`;
const itemKey = (projectId: string, number: number) => `${projectId}\n${number}`;

/**
 * What the GitHub page has read, per project, for as long as the page is open: every list, item and
 * form shows what it last had at once and asks the core again when it opens.
 */
export function createGithubStore(conn: Connection) {
  const status = cache<GithubStatus>();
  const counts = cache<GithubCounts>();
  const meta = cache<GithubMeta>();
  const issues = cache<GithubIssue>();
  const pulls = cache<GithubPull>();
  const files = cache<FileDiff[]>();
  const checking = new Set<string>();
  const previews = cache<PrPreview>();
  const [lists, setLists] = createSignal<Record<string, List>>({});
  const [filters, setFilters] = createSignal<Record<string, ListFilter>>({});
  const listAsks = new Map<string, number>();
  const ahead: { projectId: string; kind: GithubKind; number: number }[] = [];
  let aheadRunning = 0;
  const scrolls = new Map<string, number>();
  // Lists left for one of their items; coming back shows them as they were, at their scroll.
  const left = new Set<string>();
  // The issues ticked in one project's list, kept through searches and visits to an item.
  const [ticks, setTicks] = createSignal<Ticks>({ projectId: "", issues: [] });
  // Kept here rather than in the list, so a list shown again while its start runs cannot run it twice.
  const [running, setRunning] = createSignal<ReadonlySet<string>>(new Set());
  const hold = (projectId: string) => setRunning((now) => new Set(now).add(projectId));
  const release = (projectId: string) =>
    setRunning((now) => {
      const next = new Set(now);
      next.delete(projectId);
      return next;
    });
  const [said, setSaid] = createSignal<Said & { projectId: string }>();
  let saidTimer: ReturnType<typeof setTimeout> | undefined;
  function say(projectId: string, text?: string, problem = false) {
    clearTimeout(saidTimer);
    setSaid(text === undefined ? undefined : { projectId, text, problem });
    if (text !== undefined && !problem) saidTimer = setTimeout(() => setSaid(), SAID_MS);
  }

  const setList = (key: string, change: (list: List | undefined) => List) =>
    setLists((now) => ({ ...now, [key]: change(now[key]) }));

  const filter = (projectId: string, kind: GithubKind): ListFilter =>
    filters()[pairKey(projectId, kind)] ?? { closed: false, query: "", labels: [], priorityFirst: false };

  function askList(projectId: string, kind: GithubKind, cursor?: string) {
    const f = filter(projectId, kind);
    const key = listKey(projectId, kind, f);
    const mine = (listAsks.get(key) ?? 0) + 1;
    listAsks.set(key, mine);
    const params = { project_id: projectId, kind, closed: f.closed, query: searchOf(f), ...(f.priorityFirst ? { priority_first: true } : {}), ...(cursor === undefined ? {} : { cursor }) };
    if (cursor === undefined)
      setList(key, (now) => ({ items: [], total: 0, ...now, state: "loading", more: undefined, known: now?.state === "ready" || now?.known === true }));
    else setList(key, (now) => ({ items: [], total: 0, state: "ready", ...now, more: { state: "loading" } }));
    if (cursor === undefined && params.query === "" && !f.priorityFirst && (lists()[key]?.items.length ?? 0) === 0) {
      conn.request("github.list", { ...params, cached: true }).then(
        (page) => {
          const now = lists()[key];
          if (listAsks.get(key) !== mine || now?.state !== "loading" || now.items.length > 0) return;
          setList(key, () => ({ state: "loading", known: true, items: page.items, total: page.total, ...(page.cursor === undefined ? {} : { cursor: page.cursor }) }));
        },
        () => {},
      );
    }
    conn.request("github.list", params).then(
      (page) => {
        if (listAsks.get(key) !== mine) return;
        setList(key, (now) => ({
          state: "ready",
          known: true,
          items: cursor === undefined ? keepSame(now?.items, page.items) : [...(now?.items ?? []), ...page.items],
          total: page.total,
          ...(page.cursor === undefined ? {} : { cursor: page.cursor }),
        }));
        if (cursor === undefined) for (const s of page.items.slice(0, AHEAD_ROWS)) fetchAhead(projectId, s.kind, s.number);
      },
      (error: unknown) => {
        if (listAsks.get(key) !== mine) return;
        const message = messageOf(error);
        if (cursor === undefined) setList(key, (now) => ({ items: [], total: 0, ...now, state: "failed", message }));
        else setList(key, (now) => ({ items: [], total: 0, state: "ready", ...now, more: { state: "failed", message } }));
      },
    );
  }

  /** Changes an item's summary everywhere it shows in its project; another project's #12 is another item. */
  function changeSummary(projectId: string, kind: GithubKind, number: number, change: (summary: GithubSummary) => GithubSummary) {
    const same = (s: GithubSummary) => s.kind === kind && s.number === number;
    const mine = `${projectId}
`;
    batch(() => {
      setLists((now) =>
        Object.fromEntries(
          Object.entries(now).map(([key, list]) => [
            key,
            key.startsWith(mine) ? { ...list, items: list.items.map((s) => (same(s) ? change(s) : s)) } : list,
          ]),
        ),
      );
      const key = itemKey(projectId, number);
      if (kind === "issue") issues.update(key, (issue) => ({ ...issue, summary: change(issue.summary) }));
      else pulls.update(key, (pull) => ({ ...pull, summary: change(pull.summary) }));
    });
  }
  const replaceSummary = (projectId: string, summary: GithubSummary) =>
    changeSummary(projectId, summary.kind, summary.number, () => summary);

  const itemCache = (kind: GithubKind) => (kind === "issue" ? issues : pulls);
  /** Asking GitHub for an item, and asking the core for its kept copy. */
  function itemAsks(kind: GithubKind, projectId: string, number: number) {
    const key = itemKey(projectId, number);
    const params = { project_id: projectId, number };
    const kept = { ...params, cached: true };
    return kind === "issue"
      ? {
          load: () => issues.load(key, () => conn.request("github.issue", params)),
          showKept: () => issues.showKept(key, () => conn.request("github.issue", kept)),
        }
      : {
          load: () => pulls.load(key, () => conn.request("github.pull", params)),
          showKept: () => pulls.showKept(key, () => conn.request("github.pull", kept)),
        };
  }
  const loadItem = (kind: GithubKind, projectId: string, number: number) => itemAsks(kind, projectId, number).load();
  function fileAsks(projectId: string, number: number) {
    const key = itemKey(projectId, number);
    const params = { project_id: projectId, number };
    return {
      load: () => files.load(key, () => conn.request("github.pull_files", params)),
      showKept: () => files.showKept(key, () => conn.request("github.pull_files", { ...params, cached: true })),
    };
  }

  /**
   * Opens an item: what the page has shows at once, else the core's kept copy, and GitHub is asked
   * unless it was just now or is being asked already, as for an item fetched ahead.
   */
  function openItem(kind: GithubKind, projectId: string, number: number) {
    const items = itemCache(kind);
    const key = itemKey(projectId, number);
    const asks = itemAsks(kind, projectId, number);
    if (!items.pending(key)) {
      if (items.get(key)?.value !== undefined && items.freshWithin(key, FRESH_FOR_MS)) return;
      void asks.load();
    }
    asks.showKept();
  }

  function pumpAhead() {
    while (aheadRunning < AHEAD_AT_ONCE && ahead.length > 0) {
      const next = ahead.shift()!;
      const key = itemKey(next.projectId, next.number);
      const items = itemCache(next.kind);
      if (items.get(key)?.value !== undefined || items.pending(key)) continue;
      aheadRunning += 1;
      void loadItem(next.kind, next.projectId, next.number).finally(() => {
        aheadRunning -= 1;
        const changed = next.kind === "pull" ? pulls.get(key)?.value?.changed_files : undefined;
        if (changed !== undefined && changed <= AHEAD_FILES_AT_MOST && files.get(key)?.value === undefined && !files.pending(key))
          void fileAsks(next.projectId, next.number).load();
        pumpAhead();
      });
    }
  }

  /** Fetches an item before it is opened, if the page has nothing of it yet; `first` goes before the rest. */
  function fetchAhead(projectId: string, kind: GithubKind, number: number, first = false) {
    const wanted = { projectId, kind, number };
    const queued = ahead.findIndex((a) => a.projectId === projectId && a.kind === kind && a.number === number);
    if (queued >= 0) ahead.splice(queued, 1);
    if (first) ahead.unshift(wanted);
    else ahead.push(wanted);
    pumpAhead();
  }
  const currentList = (projectId: string, kind: GithubKind): List | undefined =>
    lists()[listKey(projectId, kind, filter(projectId, kind))];

  return {
    status: () => status.get(""),
    loadStatus: () => void status.load("", () => conn.request("github.status", {})),

    counts: (projectId: string) => counts.get(projectId)?.value,
    loadCounts: (projectId: string) => void counts.load(projectId, () => conn.request("github.counts", { project_id: projectId })),

    meta: (projectId: string) => meta.get(projectId),
    /** Asks again, unless an ask is already on its way. */
    loadMeta(projectId: string) {
      if (!meta.pending(projectId)) void meta.load(projectId, () => conn.request("github.meta", { project_id: projectId }));
    },
    /** Asks only when the page has none yet. */
    ensureMeta(projectId: string) {
      if (meta.get(projectId)?.value === undefined && !meta.pending(projectId))
        void meta.load(projectId, () => conn.request("github.meta", { project_id: projectId }));
    },

    filter,
    setFilter(projectId: string, kind: GithubKind, next: ListFilter) {
      setFilters((now) => ({ ...now, [pairKey(projectId, kind)]: next }));
      askList(projectId, kind);
    },

    list: currentList,
    /** The first page again, keeping what is shown until it comes. */
    loadList: (projectId: string, kind: GithubKind) => askList(projectId, kind),
    more(projectId: string, kind: GithubKind) {
      const list = currentList(projectId, kind);
      if (list?.cursor === undefined || list.state !== "ready" || list.more?.state === "loading") return;
      askList(projectId, kind, list.cursor);
    },
    /** Opens the list: asked again unless the page is coming back to it from one of its items. */
    openList(projectId: string, kind: GithubKind) {
      const key = pairKey(projectId, kind);
      if (left.delete(key) && currentList(projectId, kind)?.state === "ready") return;
      askList(projectId, kind);
    },
    saveScroll(projectId: string, kind: GithubKind, scrollTop: number) {
      scrolls.set(listKey(projectId, kind, filter(projectId, kind)), scrollTop);
    },
    /** The list is left for one of its items. */
    leaveList(projectId: string, kind: GithubKind, scrollTop: number) {
      left.add(pairKey(projectId, kind));
      scrolls.set(listKey(projectId, kind, filter(projectId, kind)), scrollTop);
    },
    scrollOf: (projectId: string, kind: GithubKind) => scrolls.get(listKey(projectId, kind, filter(projectId, kind))) ?? 0,

    ticked: (projectId: string): GithubSummary[] => (ticks().projectId === projectId ? ticks().issues : []),
    setTicked: (projectId: string, issues: GithubSummary[]) => setTicks({ projectId, issues }),
    /** Drops the ticks of every project but this one. */
    keepTicksFor(projectId: string) {
      if (untrack(ticks).projectId !== projectId) setTicks({ projectId, issues: [] });
    },
    starting: (projectId: string) => running().has(projectId),
    said: (projectId: string): Said | undefined => (said()?.projectId === projectId ? said() : undefined),
    hush: (projectId: string) => {
      if (untrack(said)?.projectId === projectId) say(projectId);
    },
    /**
     * Starts the project's ticked issues with `run`, which resolves to those that did not start.
     * Those stay ticked, as does anything ticked while it ran.
     */
    async startTicked(
      projectId: string,
      together: boolean,
      run: (issues: GithubLink[], together: boolean) => Promise<StartFailure[]>,
    ) {
      const issues = untrack(ticks).projectId === projectId ? untrack(ticks).issues : [];
      if (untrack(running).has(projectId) || issues.length === 0) return;
      hold(projectId);
      say(projectId);
      try {
        const failed = await run(issues.map(linkOf), together);
        const again = new Set(failed.map((f) => f.link.number));
        const sent = new Set(issues.map((s) => s.number));
        const now = untrack(ticks);
        if (now.projectId === projectId)
          setTicks({ projectId, issues: now.issues.filter((s) => again.has(s.number) || !sent.has(s.number)) });
        if (failed.length > 0) say(projectId, failureWords(failed), true);
        else if (together && issues.length > 1) say(projectId, `Started one session for ${issues.length} issues`);
        else say(projectId, `Started ${issues.length} ${issues.length === 1 ? "session" : "sessions"}`);
      } catch (error) {
        say(projectId, messageOf(error), true);
      } finally {
        release(projectId);
      }
    },

    /**
     * Starts issues picked somewhere other than the list, such as a chat's card, under the same
     * rule of one start per project at a time, so no issue can land in two sessions.
     */
    async startPicked(
      projectId: string,
      issues: GithubLink[],
      together: boolean,
      run: (issues: GithubLink[], together: boolean) => Promise<StartFailure[]>,
    ): Promise<StartFailure[]> {
      if (untrack(running).has(projectId)) return issues.map((link) => ({ link, message: STARTING_ALREADY }));
      hold(projectId);
      try {
        return await run(issues, together);
      } finally {
        release(projectId);
      }
    },

    /** The newest summary the page has of an item, from the item itself or any list. */
    summary(projectId: string, kind: GithubKind, number: number): GithubSummary | undefined {
      const item = itemCache(kind).get(itemKey(projectId, number))?.value;
      if (item !== undefined) return item.summary;
      for (const [key, list] of Object.entries(lists())) {
        if (!key.startsWith(`${projectId}\n${kind}\n`)) continue;
        const hit = list.items.find((s) => s.number === number);
        if (hit !== undefined) return hit;
      }
      return undefined;
    },

    fetchAhead,

    issue: (projectId: string, number: number) => issues.get(itemKey(projectId, number)),
    openIssue: (projectId: string, number: number) => openItem("issue", projectId, number),
    loadIssue: (projectId: string, number: number) => void loadItem("issue", projectId, number),
    pull: (projectId: string, number: number) => pulls.get(itemKey(projectId, number)),
    openPull: (projectId: string, number: number) => openItem("pull", projectId, number),
    loadPull: (projectId: string, number: number) => void loadItem("pull", projectId, number),
    /** Asks for the checks alone, unless they are being asked already. A failed ask changes nothing. */
    async refreshChecks(projectId: string, number: number) {
      const key = itemKey(projectId, number);
      if (checking.has(key)) return;
      checking.add(key);
      try {
        const fresh = await conn.request("github.pull_checks", { project_id: projectId, number });
        const pull = pulls.get(key)?.value;
        if (pull === undefined) return;
        const checks = keepSame(pull.checks, fresh.checks);
        if (checks === pull.checks) return;
        batch(() => {
          pulls.update(key, (now) => ({ ...now, checks }));
          changeSummary(projectId, "pull", number, ({ checks: _, ...summary }) =>
            fresh.summary === undefined ? summary : { ...summary, checks: fresh.summary },
          );
        });
      } catch {
        // The page keeps the checks it has; the next ask may be answered.
      } finally {
        checking.delete(key);
      }
    },
    files: (projectId: string, number: number) => files.get(itemKey(projectId, number)),
    loadFiles: (projectId: string, number: number) => void fileAsks(projectId, number).load(),
    /**
     * Asks unless the files came just now or are being asked already, as when the pull request opened;
     * the core's kept copy shows meanwhile.
     */
    openFiles(projectId: string, number: number) {
      const key = itemKey(projectId, number);
      const asks = fileAsks(projectId, number);
      if (!files.pending(key)) {
        if (files.get(key)?.value !== undefined && files.freshWithin(key, FRESH_FOR_MS)) return;
        void asks.load();
      }
      asks.showKept();
    },

    preview: (sessionId: string) => previews.get(sessionId),
    loadPreview: (sessionId: string) => void previews.load(sessionId, () => conn.request("github.pr_preview", { session_id: sessionId })),

    async comment(projectId: string, kind: GithubKind, number: number, body: string): Promise<GithubComment> {
      const posted = await conn.request("github.comment", { project_id: projectId, number, body });
      // REST names a full-size picture; the timeline's 64 px one is already loaded.
      const viewerAvatar = meta.get(projectId)?.value?.viewer_avatar_url;
      const comment = viewerAvatar === undefined ? posted : { ...posted, avatar_url: viewerAvatar };
      let summary: GithubSummary | undefined;
      const add = <T extends GithubIssue | GithubPull>(item: T): T => {
        summary = { ...item.summary, comments: item.summary.comments + 1 };
        return { ...item, summary, timeline: [...item.timeline, { type: "comment" as const, ...comment }] };
      };
      if (kind === "issue") issues.update(itemKey(projectId, number), add);
      else pulls.update(itemKey(projectId, number), add);
      if (summary !== undefined) replaceSummary(projectId, summary);
      return comment;
    },

    async setOpen(projectId: string, kind: GithubKind, number: number, open: boolean) {
      const summary = await conn.request("github.set_state", { project_id: projectId, kind, number, open });
      replaceSummary(projectId, summary);
      void counts.load(projectId, () => conn.request("github.counts", { project_id: projectId }));
      return summary;
    },

    async createIssue(params: GithubCreateIssueParams): Promise<GithubLink> {
      const link = await conn.request("github.create_issue", params);
      void counts.load(params.project_id, () => conn.request("github.counts", { project_id: params.project_id }));
      return link;
    },

    writeIssue: (projectId: string, run: string, text: string) =>
      conn.request("github.write_issue", { project_id: projectId, run, text }),

    stopWritingIssue: (projectId: string, run: string) => conn.request("github.write_issue_stop", { project_id: projectId, run }),

    async createPull(projectId: string, params: GithubCreatePrParams): Promise<GithubLink> {
      const link = await conn.request("github.create_pr", params);
      void counts.load(projectId, () => conn.request("github.counts", { project_id: projectId }));
      return link;
    },
  };
}

export type GithubStore = ReturnType<typeof createGithubStore>;
