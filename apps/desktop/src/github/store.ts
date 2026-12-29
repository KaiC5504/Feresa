import { batch, createSignal, untrack } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import { count } from "../flows/losses";
import type { FileDiff } from "../protocol/FileDiff";
import type { GithubChange } from "../protocol/GithubChange";
import type { GithubClosedAs } from "../protocol/GithubClosedAs";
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
import type { IssueFile } from "../protocol/IssueFile";
import type { OutsideTextParams } from "../protocol/OutsideTextParams";
import type { PrPreview } from "../protocol/PrPreview";
import { messageOf, type StartFailure } from "../state/app";
import { withMember } from "../state/collections";
import { applied, type GithubItem, type Known, NEW_LABEL } from "./applied";
import { linkOf, numbersWords } from "./links";
import { createLists } from "./lists";
import { createOutside } from "./outside";
import { keepSame } from "./same";
import { createWritten } from "./written";

const STARTING_ALREADY = "Another start in this project is still under way.";

/** Something asked of the core; `value` stays from the last answer while it is asked again or fails. */
export type Load<T> = { state: "loading" | "ready" | "failed"; value?: T; message?: string };

/** An item fetched this recently is shown as it is when opened, without asking GitHub again. */
const FRESH_FOR_MS = 30_000;
/** Items fetched ahead of being opened, at most this many at a time. */
const AHEAD_AT_ONCE = 2;
/** A pull request fetched ahead has its files fetched too when it changes at most this many; more run to megabytes. */
const AHEAD_FILES_AT_MOST = 50;
/** How long "Started 3 sessions" stays; github.css fades it out over its last 360 ms. */
const SAID_MS = 2400;

/** The changes of an item the core has not answered yet, which show already. */
type Going = {
  /** The item without them. */
  base?: GithubItem;
  changes: GithubChange[];
  /** How many asks wait, and the newest of them: they go one after another. */
  waiting: number;
  last: Promise<unknown>;
};

type Ticks = { projectId: string; issues: GithubSummary[] };
/** The last word on a start from the ticked issues. */
export type Said = { text: string; problem: boolean };

/** Resolves to those that did not start. */
type StartIssues = (issues: GithubLink[], together: boolean) => Promise<StartFailure[]>;

/** One line per reason: `#3 and #4 did not start: …`. */
function failureWords(failed: StartFailure[]): string {
  const byMessage = new Map<string, number[]>();
  for (const { link, message } of failed) byMessage.set(message, [...(byMessage.get(message) ?? []), link.number]);
  return [...byMessage].map(([message, numbers]) => `${numbersWords(numbers)} did not start: ${message}`).join("\n");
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
    /** Every value is asked for again when it is opened next. */
    expire: () => fetched.clear(),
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
    /** The answer on its way is not taken. */
    drop(key: string) {
      asks.set(key, (asks.get(key) ?? 0) + 1);
      pending.delete(key);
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

type Cache<T> = ReturnType<typeof cache<T>>;

const pairKey = (projectId: string, kind: GithubKind) => `${projectId}\n${kind}`;
/** On GitHub an issue and a pull request never share a number. */
export const itemKey = (projectId: string, number: number) => `${projectId}\n${number}`;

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
  const lists = createLists(conn, fetchAhead);
  const written = createWritten();
  const going = new Map<string, Going>();
  const ahead: { projectId: string; kind: GithubKind; number: number }[] = [];
  let aheadRunning = 0;
  const scrolls = new Map<string, number>();
  const saveScroll = (projectId: string, kind: GithubKind, scrollTop: number) => void scrolls.set(lists.keyOf(projectId, kind), scrollTop);
  // Lists left for one of their items; coming back shows them as they were, at their scroll.
  const left = new Set<string>();
  // The issues ticked in one project's list, kept through searches and visits to an item.
  const [ticks, setTicks] = createSignal<Ticks>({ projectId: "", issues: [] });
  // Kept here rather than in the list, so a list shown again while its start runs cannot run it twice.
  const [running, setRunning] = createSignal<ReadonlySet<string>>(new Set());
  const [said, setSaid] = createSignal<Said & { projectId: string }>();
  let saidTimer: ReturnType<typeof setTimeout> | undefined;
  function say(projectId: string, text?: string, problem = false) {
    clearTimeout(saidTimer);
    setSaid(text === undefined ? undefined : { projectId, text, problem });
    if (text !== undefined && !problem) saidTimer = setTimeout(() => setSaid(), SAID_MS);
  }

  /**
   * Starts issues picked somewhere other than the list, such as a chat's card, under the same
   * rule of one start per project at a time, so no issue can land in two sessions.
   */
  async function startPicked(projectId: string, issues: GithubLink[], together: boolean, run: StartIssues): Promise<StartFailure[]> {
    if (untrack(running).has(projectId)) return issues.map((link) => ({ link, message: STARTING_ALREADY }));
    setRunning((now) => withMember(now, projectId, true));
    try {
      return await run(issues, together);
    } finally {
      setRunning((now) => withMember(now, projectId, false));
    }
  }

  const loadCounts = (projectId: string) => void counts.load(projectId, () => conn.request("github.counts", { project_id: projectId }));
  const loadMeta = (projectId: string) => void meta.load(projectId, () => conn.request("github.meta", { project_id: projectId }));
  const known = (projectId: string): Known => ({
    meta: meta.get(projectId)?.value,
    issue(number) {
      const summary = lists.find(projectId, "issue", number);
      return summary === undefined ? undefined : { ...linkOf(summary), state: summary.state };
    },
  });

  /** Shows the item as its waiting changes make it, also in the lists. */
  function showGoing(kind: GithubKind, projectId: string, number: number, { base, changes }: Going) {
    if (base === undefined) return;
    const shown = changes.reduce((item, change) => applied(item, change, known(projectId)), base);
    // Newer than any copy a list was already asking for, which would bring the old one back.
    const summary = shown.summary === base.summary ? shown.summary : { ...shown.summary, updated_ms: base.summary.updated_ms + 1 };
    batch(() => {
      itemCache(kind).update(itemKey(projectId, number), (now) => keepSame(now, { ...shown, summary }));
      lists.change(projectId, kind, number, () => summary);
    });
  }

  /** Changes an item wherever it shows; its waiting changes stay on top. */
  function changeItem<T extends GithubItem>(kind: GithubKind, projectId: string, number: number, change: (item: T) => T) {
    const waiting = going.get(pairKey(itemKey(projectId, number), kind));
    if (waiting?.base === undefined) return itemCache(kind).update(itemKey(projectId, number), (item) => change(item as T));
    waiting.base = change(waiting.base as T);
    showGoing(kind, projectId, number, waiting);
  }

  /**
   * Runs `ask` once every earlier one of the item is answered. `change` shows at once and goes again
   * if it fails. The item is read when the last one is answered, and no answer asked for before counts.
   */
  async function inTurn<R>(kind: GithubKind, projectId: string, number: number, ask: () => Promise<R>, change?: GithubChange): Promise<R> {
    const key = pairKey(itemKey(projectId, number), kind);
    const mine: Going = going.get(key) ?? { base: itemCache(kind).get(itemKey(projectId, number))?.value, changes: [], waiting: 0, last: Promise.resolve() };
    if (mine.waiting === 0) itemCache(kind).drop(itemKey(projectId, number));
    going.set(key, mine);
    mine.waiting += 1;
    if (change !== undefined) {
      mine.changes.push(change);
      showGoing(kind, projectId, number, mine);
    }
    const before = mine.last;
    const answer = before.then(ask);
    mine.last = answer.catch(() => {});
    try {
      const result = await answer;
      if (change !== undefined && mine.base !== undefined) mine.base = applied(mine.base, change, known(projectId));
      return result;
    } finally {
      if (change !== undefined) {
        mine.changes.splice(mine.changes.indexOf(change), 1);
        showGoing(kind, projectId, number, mine);
      }
      mine.waiting -= 1;
      if (mine.waiting === 0) {
        going.delete(key);
        if (itemCache(kind).get(itemKey(projectId, number)) !== undefined) void readBack(kind, projectId, number);
      }
    }
  }

  async function readBack(kind: GithubKind, projectId: string, number: number) {
    await loadItem(kind, projectId, number);
    const load = itemCache(kind).get(itemKey(projectId, number));
    if (load?.state === "ready" && load.value !== undefined) lists.change(projectId, kind, number, () => load.value!.summary);
  }

  /** Changes an item's summary everywhere it shows in its project; another project's #12 is another item. */
  function changeSummary(projectId: string, kind: GithubKind, number: number, change: (summary: GithubSummary) => GithubSummary) {
    batch(() => {
      lists.change(projectId, kind, number, change);
      changeItem(kind, projectId, number, (item) => ({ ...item, summary: change(item.summary) }));
    });
  }
  const replaceSummary = (projectId: string, summary: GithubSummary) =>
    changeSummary(projectId, summary.kind, summary.number, () => summary);

  // Each holds only its own kind, which a cache asked for by `kind` cannot say.
  const itemCache = (kind: GithubKind) => (kind === "issue" ? issues : pulls) as unknown as Cache<GithubItem>;
  /** Asking GitHub for something of an item, and asking the core for its kept copy. */
  function asksOf<T>(from: Cache<T>, method: "github.issue" | "github.pull" | "github.pull_files", projectId: string, number: number) {
    const key = itemKey(projectId, number);
    const ask = (cached?: boolean) => conn.request(method, { project_id: projectId, number, cached }) as Promise<T>;
    const kept = () => ask(true);
    return { key, kept, load: () => from.load(key, () => ask()), showKept: () => from.showKept(key, kept) };
  }
  const itemAsks = (kind: GithubKind, projectId: string, number: number) =>
    asksOf(itemCache(kind), kind === "issue" ? "github.issue" : "github.pull", projectId, number);
  const fileAsks = (projectId: string, number: number) => asksOf(files, "github.pull_files", projectId, number);
  /** While a change waits nothing is read: the item is read again after the last one. */
  const loadItem = (kind: GithubKind, projectId: string, number: number): Promise<void> =>
    going.has(pairKey(itemKey(projectId, number), kind)) ? Promise.resolve() : itemAsks(kind, projectId, number).load();

  /**
   * Shows what the page has at once, else the core's kept copy, and asks GitHub unless it was just now
   * or is being asked already, as for an item fetched ahead.
   */
  function open<T>(from: Cache<T>, { key, load, showKept }: ReturnType<typeof asksOf<T>>, ask = load) {
    if (!from.pending(key)) {
      if (from.get(key)?.value !== undefined && from.freshWithin(key, FRESH_FOR_MS)) return;
      void ask();
    }
    showKept();
  }
  const openItem = (kind: GithubKind, projectId: string, number: number) =>
    open(itemCache(kind), itemAsks(kind, projectId, number), () => loadItem(kind, projectId, number));

  /**
   * Shows which texts by outsiders agents may read by now. The core works that out on every read, so its
   * kept copy says it without asking GitHub.
   */
  async function readMarks({ project_id: projectId, kind, number }: OutsideTextParams, wide: boolean) {
    if (wide) {
      issues.expire();
      pulls.expire();
      for (const each of ["issue", "pull"] as const) if (lists.list(projectId, each) !== undefined) lists.refresh(projectId, each);
    }
    const { key, kept } = itemAsks(kind, projectId, number);
    // It is read again after the last of its changes, which the kept copy may lack.
    const isChanging = () => going.has(pairKey(key, kind));
    if (isChanging()) return;
    try {
      const item = await kept();
      if (isChanging()) return;
      batch(() => {
        itemCache(kind).update(key, (now) => keepSame(now, item));
        lists.change(projectId, kind, number, ({ outside: _, ...summary }) =>
          item.summary.outside === undefined ? summary : { ...summary, outside: item.summary.outside },
        );
      });
    } catch {
      await readBack(kind, projectId, number);
    }
  }
  const outside = createOutside(conn, {
    marks: readMarks,
    again: ({ project_id, kind, number }) => void readBack(kind, project_id, number),
  });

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

  function made(projectId: string, link: GithubLink, labels: string[]) {
    const known = meta.get(projectId)?.value;
    lists.add(projectId, {
      kind: "issue",
      number: link.number,
      title: link.title,
      state: "open",
      draft: false,
      author: known?.viewer ?? "",
      ...(known?.viewer_avatar_url === undefined ? {} : { avatar_url: known.viewer_avatar_url }),
      created_ms: Date.now(),
      // Older than any answer of GitHub's, so the first one takes its place whatever this PC's clock says.
      updated_ms: 0,
      comments: 0,
      labels: labels.map((name) => known?.labels.find((label) => label.name === name) ?? { name, color: NEW_LABEL }),
      url: link.url,
    });
    loadCounts(projectId);
  }

  return {
    status: () => status.get(""),
    loadStatus: () => void status.load("", () => conn.request("github.status", {})),

    counts: (projectId: string) => counts.get(projectId)?.value,
    loadCounts,

    meta: (projectId: string) => meta.get(projectId),
    /** Asks again, unless an ask is already on its way. */
    loadMeta(projectId: string) {
      if (!meta.pending(projectId)) loadMeta(projectId);
    },
    /** Asks only when the page has none yet. */
    ensureMeta(projectId: string) {
      if (meta.get(projectId)?.value === undefined && !meta.pending(projectId))
        loadMeta(projectId);
    },

    filter: lists.filter,
    /** Shows what is known to match at once, and asks GitHub only for what may be missing. */
    setFilter: lists.setFilter,

    list: lists.list,
    /** Every item again, keeping what is shown until they come. */
    loadList: lists.refresh,
    more: lists.more,
    fold: lists.fold,
    /** Opens the list: what changed is asked for unless the page is coming back to it from one of its items. */
    openList(projectId: string, kind: GithubKind) {
      if (left.delete(pairKey(projectId, kind)) && lists.list(projectId, kind)?.state === "ready") return;
      lists.open(projectId, kind);
    },
    saveScroll,
    /** The list is left for one of its items. */
    leaveList(projectId: string, kind: GithubKind, scrollTop: number) {
      left.add(pairKey(projectId, kind));
      saveScroll(projectId, kind, scrollTop);
    },
    scrollOf: (projectId: string, kind: GithubKind) => scrolls.get(lists.keyOf(projectId, kind)) ?? 0,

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
    /** Starts the project's ticked issues. Those that did not start stay ticked, as does anything ticked while it ran. */
    async startTicked(projectId: string, together: boolean, run: StartIssues) {
      const issues = untrack(ticks).projectId === projectId ? untrack(ticks).issues : [];
      if (untrack(running).has(projectId) || issues.length === 0) return;
      say(projectId);
      try {
        const failed = await startPicked(projectId, issues.map(linkOf), together, run);
        const again = new Set(failed.map((f) => f.link.number));
        const sent = new Set(issues.map((s) => s.number));
        const now = untrack(ticks);
        if (now.projectId === projectId)
          setTicks({ projectId, issues: now.issues.filter((s) => again.has(s.number) || !sent.has(s.number)) });
        if (failed.length > 0) say(projectId, failureWords(failed), true);
        else if (together && issues.length > 1) say(projectId, `Started one session for ${issues.length} issues`);
        else say(projectId, `Started ${count(issues.length, "session")}`);
      } catch (error) {
        say(projectId, messageOf(error), true);
      }
    },
    startPicked,

    /** The newest summary the page has of an item, from the item itself or any list. */
    summary(projectId: string, kind: GithubKind, number: number): GithubSummary | undefined {
      const item = itemCache(kind).get(itemKey(projectId, number))?.value;
      return item === undefined ? lists.find(projectId, kind, number) : item.summary;
    },

    written,
    outside,

    everyOpen: lists.everyOpen,
    every: lists.every,
    /** Items GitHub finds for the words, open and closed, or the one of that number. */
    async search(projectId: string, words: string): Promise<GithubSummary[]> {
      const number = /^#?(\d+)$/.exec(words.trim())?.[1];
      const found =
        number === undefined
          ? (
              await Promise.all(
                [false, true].map((closed) => conn.request("github.list", { project_id: projectId, kind: "issue", closed, query: words.trim() })),
              )
            ).flatMap((page) => page.items)
          : await conn.request("github.summary", { project_id: projectId, kind: "issue", number: Number(number) }).then(
              (summary) => [summary],
              (error: unknown) => {
                if (error instanceof RpcFailure && error.code === "not_found") return [];
                throw error;
              },
            );
      lists.take(projectId, "issue", found);
      return found;
    },
    readOpen: lists.readOpen,
    /** Takes in an issue made here, which GitHub's search may not show yet. */
    made,
    /** Takes in an item changed by somebody else, and reads again what the page has of it. */
    changedElsewhere(projectId: string, summary: GithubSummary) {
      const { kind, number } = summary;
      if (lists.find(projectId, kind, number) === undefined) lists.add(projectId, summary);
      else replaceSummary(projectId, summary);
      if (itemCache(kind).get(itemKey(projectId, number)) !== undefined) void loadItem(kind, projectId, number);
      if (counts.get(projectId) !== undefined) loadCounts(projectId);
    },
    /** An item that is gone from the project. */
    forget(projectId: string, kind: GithubKind, number: number) {
      lists.remove(projectId, kind, number);
      written.forget(itemKey(projectId, number));
      if (counts.get(projectId) !== undefined) loadCounts(projectId);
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
          changeItem<GithubPull>("pull", projectId, number, (now) => ({ ...now, checks }));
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
    openFiles: (projectId: string, number: number) => open(files, fileAsks(projectId, number)),

    preview: (sessionId: string) => previews.get(sessionId),
    loadPreview: (sessionId: string) => void previews.load(sessionId, () => conn.request("github.pr_preview", { session_id: sessionId })),

    comment: (projectId: string, kind: GithubKind, number: number, body: string): Promise<GithubComment> => inTurn(kind, projectId, number, async () => {
      const posted = await conn.request("github.comment", { project_id: projectId, number, body });
      // REST names a full-size picture; the timeline's 64 px one is already loaded.
      const viewerAvatar = meta.get(projectId)?.value?.viewer_avatar_url;
      const comment = viewerAvatar === undefined ? posted : { ...posted, avatar_url: viewerAvatar };
      let summary: GithubSummary | undefined;
      const add = <T extends GithubItem>(item: T): T => {
        // A read that was told of the comment can be back first.
        if (item.timeline.some((entry) => entry.type === "comment" && entry.id === comment.id)) return item;
        summary = { ...item.summary, comments: item.summary.comments + 1 };
        return { ...item, summary, timeline: [...item.timeline, { type: "comment" as const, ...comment }] };
      };
      changeItem(kind, projectId, number, add);
      if (summary !== undefined) replaceSummary(projectId, summary);
      return comment;
    }),

    async setOpen(projectId: string, kind: GithubKind, number: number, open: boolean, why: { closed_as?: GithubClosedAs; duplicate_of?: number } = {}) {
      const summary = await inTurn(kind, projectId, number, async () => {
        const answer = await conn.request("github.set_state", { project_id: projectId, kind, number, open, ...why });
        replaceSummary(projectId, answer);
        if (kind === "issue")
          changeItem<GithubIssue>("issue", projectId, number, ({ closed_as: _, duplicate_of: __, ...issue }) => {
            const of = why.duplicate_of === undefined ? undefined : known(projectId).issue?.(why.duplicate_of);
            return open ? issue : { ...issue, closed_as: why.closed_as ?? "completed", ...(of === undefined ? {} : { duplicate_of: of }) };
          });
        return answer;
      });
      loadCounts(projectId);
      return summary;
    },

    /** Shows at once; rejects with why it was not made, and then it no longer shows. */
    async change(projectId: string, kind: GithubKind, number: number, change: GithubChange): Promise<void> {
      await inTurn(kind, projectId, number, () => conn.request("github.change", { project_id: projectId, kind, number, change }), change);
    },

    async createIssue(params: GithubCreateIssueParams): Promise<GithubLink> {
      const link = await conn.request("github.create_issue", params);
      made(params.project_id, link, params.labels);
      return link;
    },

    /** `onSoFar` hears the title and the body as far as Claude has written them, until it is done. */
    writeIssue(projectId: string, run: string, text: string, files: IssueFile[], onSoFar: (written: { title: string; body: string }) => void) {
      const off = conn.on("github.issue_so_far", ({ run: of, title, body }) => {
        if (of === run) onSoFar({ title, body });
      });
      return conn.request("github.write_issue", { project_id: projectId, run, text, files }).finally(off);
    },

    stopWritingIssue: (projectId: string, run: string) => conn.request("github.write_issue_stop", { project_id: projectId, run }),

    async createPull(projectId: string, params: GithubCreatePrParams): Promise<GithubLink> {
      const link = await conn.request("github.create_pr", params);
      loadCounts(projectId);
      return link;
    },
  };
}

export type GithubStore = ReturnType<typeof createGithubStore>;
