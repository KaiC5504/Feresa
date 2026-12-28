import { batch, createSignal } from "solid-js";
import type { Connection } from "../client/connection";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubPage } from "../protocol/GithubPage";
import type { GithubSummary } from "../protocol/GithubSummary";
import { messageOf } from "../state/app";
import { keepSame } from "./same";

/**
 * `labels` are names of the project's labels; an item shows only when it has every one of them.
 * `priorityFirst` puts the items by their priority label, rather than the newest first.
 */
export type ListFilter = { closed: boolean; query: string; labels: string[]; priorityFirst: boolean };

export type List = {
  state: "loading" | "ready" | "failed";
  /** The rows to show; `more` adds to them. */
  items: GithubSummary[];
  /**
   * The rare issues, folded under the others: how many, and once unfolded the rows to show.
   * `atLeast` says that not every issue is known, so there can be more.
   */
  folded?: { count: number; atLeast: boolean; open: boolean; items: GithubSummary[] };
  message?: string;
  /** What it holds was a real answer once, from GitHub or the core's kept copy, though maybe not fresh. */
  known?: boolean;
  /** The next rows on their way, or why they did not come. */
  more?: { state: "loading" } | { state: "failed"; message: string };
};

/** Issues the owner will hardly ever meet, which stand apart from what to do next. */
export const RARE = "rare";
/** Issues that are rare or wait for something. */
export const LOW = "priority: low";
/** The labels a list is sorted by, as the core sorts by them. */
export const PRIORITIES = ["priority: high", "priority: medium", LOW];
const has = (summary: GithubSummary, name: string) => summary.labels.some((label) => label.name.toLowerCase() === name);
export const isRare = (summary: GithubSummary) => has(summary, RARE);
export const isLow = (summary: GithubSummary) => has(summary, LOW);

/** One for each category a title starts with, which the core sets by the title. */
export const CATEGORY_LABELS = ["bug", "performance", "feature", "improvement", "design", "security", "tests", "documentation", "question"];

/** Rows shown at first, and added each time the end is reached. */
const ROWS = 30;
/** GitHub's search never gives more than this many, however many match. */
const SEARCH_MOST = 1000;
/** A change of filter asks nothing again that was answered this recently. */
const FRESH_FOR_MS = 30_000;
/** Changes are asked for from this long before the last read: GitHub's search runs behind, and clocks differ. */
const OVERLAP_MS = 10 * 60_000;
/** The top rows of a list fetched ahead once it loads. */
const AHEAD_ROWS = 5;

/** How much of one project's open or closed items is known. */
type Reading = {
  state: "loading" | "ready" | "failed";
  message?: string;
  known: boolean;
  /** Every item is known, so labels and priorities need no answer from GitHub. */
  complete: boolean;
  /** Its pages are being read. */
  going: boolean;
  /** Where the read of every item stopped, and why. */
  stopped?: { cursor: string; upTo: number; began: number; message: string };
};

/** GitHub's answer to a filter the known items cannot answer alone. */
type Answer = {
  state: "loading" | "ready" | "failed";
  message?: string;
  known: boolean;
  /** The numbers it named, in its order. */
  hits: number[];
  cursor?: string;
  more?: List["more"];
};

type Items = ReadonlyMap<number, GithubSummary>;
const NONE: Items = new Map();

const pairKey = (projectId: string, kind: GithubKind) => `${projectId}\n${kind}`;
const readingKey = (projectId: string, kind: GithubKind, closed: boolean) => `${projectId}\n${kind}\n${closed}`;
const itemKey = (projectId: string, kind: GithubKind, number: number) => `${projectId}\n${kind}\n${number}`;
const listKey = (projectId: string, kind: GithubKind, filter: ListFilter) =>
  [projectId, kind, filter.closed, filter.priorityFirst, filter.query, ...filter.labels].join("\n");

const wordsOf = (filter: ListFilter) => filter.query.toLowerCase().split(/\s+/).filter((word) => word !== "");
/** The filter's labels and words as one GitHub search. */
const searchOf = (filter: ListFilter) =>
  [...filter.labels.map((name) => `label:"${name}"`), filter.query.trim()].join(" ").trim();
/** Whether the words use GitHub's search language, such as `author:me`, which only GitHub can answer. */
const inSearchLanguage = (query: string) => /["()]|(^|\s)(-\S|[\w-]+:\S|(AND|OR|NOT)(\s|$))/.test(query);

const isClosed = (summary: GithubSummary) => summary.state !== "open";
function rank(summary: GithubSummary) {
  const at = PRIORITIES.findIndex((name) => summary.labels.some((label) => label.name === name));
  return at === -1 ? PRIORITIES.length : at;
}
const newestFirst = (a: GithubSummary, b: GithubSummary) => b.created_ms - a.created_ms || b.number - a.number;

/**
 * The issues and pull requests of each project. Every item read is kept once, whatever list it came
 * from, and a filter shows its matches among them at once; the rest is read in the background.
 */
export function createLists(conn: Connection, fetchAhead: (projectId: string, kind: GithubKind, number: number) => void) {
  const [items, setItems] = createSignal<Record<string, Items>>({});
  const [readings, setReadings] = createSignal<Record<string, Reading>>({});
  const [answers, setAnswers] = createSignal<Record<string, Answer>>({});
  const [filters, setFilters] = createSignal<Record<string, ListFilter>>({});
  const [shown, setShown] = createSignal<Record<string, number>>({});
  const [unfolded, setUnfolded] = createSignal<ReadonlySet<string>>(new Set());
  const reads = new Map<string, number>();
  // Lists opened again while their items are still being read, so what changed since is asked after.
  const again = new Set<string>();
  // When the last finished read began: everything changed before then is known.
  const readFrom = new Map<string, number>();
  // How many more items were known than GitHub counted after the last whole read.
  const surplus = new Map<string, number>();
  // When an item was made, closed or reopened here, which GitHub's search may not show yet.
  const moved = new Map<string, number>();
  const fetched = new Map<string, number>();
  const asks = new Map<string, number>();

  const freshNow = (key: string) => Date.now() - (fetched.get(key) ?? -Infinity) < FRESH_FOR_MS;
  const filter = (projectId: string, kind: GithubKind): ListFilter =>
    filters()[pairKey(projectId, kind)] ?? { closed: false, query: "", labels: [], priorityFirst: false };
  const known = (projectId: string, kind: GithubKind) => items()[pairKey(projectId, kind)] ?? NONE;
  const setReading = (key: string, change: Partial<Reading>) =>
    setReadings((now) => ({ ...now, [key]: { ...(now[key] ?? { state: "loading", known: false, complete: false, going: false }), ...change } }));
  const setAnswer = (key: string, change: Partial<Answer>) =>
    setAnswers((now) => ({ ...now, [key]: { ...(now[key] ?? { state: "loading", known: false, hits: [] }), ...change } }));
  const showMore = (key: string) => setShown((now) => ({ ...now, [key]: (now[key] ?? ROWS) + ROWS }));

  /** Takes in `fresh`, keeping a copy that is newer already, and forgets the items `gone` names. */
  function merge(projectId: string, kind: GithubKind, fresh: GithubSummary[], gone: (summary: GithubSummary) => boolean = () => false) {
    const after = new Map(known(projectId, kind));
    for (const summary of after.values()) if (gone(summary)) after.delete(summary.number);
    for (const summary of fresh) {
      const old = after.get(summary.number);
      if (old === undefined || old.updated_ms <= summary.updated_ms) after.set(summary.number, keepSame(old, summary));
    }
    setItems((now) => ({ ...now, [pairKey(projectId, kind)]: after }));
  }

  /**
   * Takes in a page of the whole list, newest first, and forgets the items of its stretch it does not
   * name: they were closed, reopened, moved or deleted. Returns where the next page's stretch begins.
   */
  function takePage(projectId: string, kind: GithubKind, closed: boolean, page: GithubPage, upTo: number): number {
    const named = new Set(page.items.map((summary) => summary.number));
    const last = page.items.at(-1)?.created_ms ?? upTo;
    const downTo = page.cursor === undefined && page.total <= SEARCH_MOST ? -Infinity : last;
    merge(
      projectId,
      kind,
      page.items,
      (s) =>
        isClosed(s) === closed &&
        !(Date.now() - (moved.get(itemKey(projectId, kind, s.number)) ?? -Infinity) < OVERLAP_MS) &&
        !named.has(s.number) && s.created_ms < upTo && s.created_ms > downTo,
    );
    return last;
  }

  /**
   * Reads a project's open or closed items: every page the first time or with `whole`, after that the
   * first page and what changed. What is known stays shown meanwhile.
   */
  async function read(projectId: string, kind: GithubKind, closed: boolean, whole = false, recount = false): Promise<void> {
    const key = readingKey(projectId, kind, closed);
    const mine = (reads.get(key) ?? 0) + 1;
    const live = () => reads.get(key) === mine;
    const began = Date.now();
    const now = readings()[key];
    const from = readFrom.get(key);
    const changesOnly = !whole && from !== undefined;
    reads.set(key, mine);
    setReading(key, { state: "loading", message: undefined, going: true, stopped: undefined });

    const params = { project_id: projectId, kind, closed, query: "" };
    if (now?.known !== true)
      conn.request("github.list", { ...params, cached: true }).then(
        (page) => {
          if (!live() || readings()[key]?.known === true) return;
          batch(() => {
            merge(projectId, kind, page.items);
            setReading(key, { known: true });
          });
        },
        () => {},
      );
    const changed = async (inClosed: boolean) => {
      const query = `updated:>=${new Date(from! - OVERLAP_MS).toISOString().slice(0, 19)}Z`;
      const found: GithubSummary[] = [];
      let cursor: string | undefined;
      do {
        const page: GithubPage = await conn.request("github.list", { ...params, closed: inClosed, query, ...(cursor === undefined ? {} : { cursor }) });
        found.push(...page.items);
        cursor = page.cursor;
      } while (cursor !== undefined && live());
      return found;
    };

    try {
      const [first, ...changes] = await Promise.all([
        conn.request("github.list", params),
        ...(changesOnly ? [changed(closed), changed(!closed)] : []),
      ]);
      if (!live()) return;
      let upTo = Infinity;
      batch(() => {
        merge(projectId, kind, changes.flat());
        upTo = takePage(projectId, kind, closed, first, upTo);
        setReading(key, { state: "ready", known: true });
      });
      fetched.set(key, Date.now());
      for (const s of first.items.slice(0, AHEAD_ROWS)) fetchAhead(projectId, s.kind, s.number);
      // An item deleted or moved to another project is in no answer; only the count tells.
      const matches = now?.complete !== true || extra(projectId, kind, closed, first.total) === surplus.get(key);
      if (changesOnly && matches) finish(projectId, kind, closed, began);
      else await readOn(projectId, kind, closed, mine, began, first, upTo, recount);
    } catch (error) {
      if (!live()) return;
      again.delete(key);
      setReading(key, { state: "failed", going: false, message: messageOf(error) });
    }
  }

  function extra(projectId: string, kind: GithubKind, closed: boolean, total: number) {
    let count = 0;
    for (const summary of known(projectId, kind).values()) if (isClosed(summary) === closed) count += 1;
    return count - total;
  }

  /** Reads the pages after `page` to the last one. */
  async function readOn(projectId: string, kind: GithubKind, closed: boolean, mine: number, began: number, page: GithubPage, upTo: number, recount = false): Promise<void> {
    const key = readingKey(projectId, kind, closed);
    while (page.cursor !== undefined) {
      const cursor = page.cursor;
      try {
        page = await conn.request("github.list", { project_id: projectId, kind, closed, query: "", cursor });
      } catch (error) {
        if (reads.get(key) !== mine) return;
        again.delete(key);
        setReading(key, { going: false, stopped: { cursor, upTo, began, message: messageOf(error) } });
        return;
      }
      if (reads.get(key) !== mine) return;
      upTo = takePage(projectId, kind, closed, page, upTo);
    }
    const complete = page.total <= SEARCH_MOST;
    const over = extra(projectId, kind, closed, page.total);
    // The pages shift up when an item closes while they are read, which skips one. Only once, as
    // GitHub's count can stay ahead of what it lists.
    if (complete && over < 0 && !recount) return read(projectId, kind, closed, true, true);
    surplus.set(key, over);
    setReading(key, { complete });
    finish(projectId, kind, closed, began);
  }

  function finish(projectId: string, kind: GithubKind, closed: boolean, began: number) {
    const key = readingKey(projectId, kind, closed);
    readFrom.set(key, began);
    setReading(key, { going: false });
    if (again.delete(key)) void read(projectId, kind, closed);
  }

  /** Goes on from the page a read stopped at. */
  function resume(projectId: string, kind: GithubKind, closed: boolean, stopped: NonNullable<Reading["stopped"]>) {
    const key = readingKey(projectId, kind, closed);
    const mine = (reads.get(key) ?? 0) + 1;
    reads.set(key, mine);
    setReading(key, { going: true, stopped: undefined });
    // The pages read before the stop may have changed since.
    again.add(key);
    void readOn(projectId, kind, closed, mine, stopped.began, { items: [], total: 0, cursor: stopped.cursor }, stopped.upTo);
  }

  /** Whether only GitHub can say everything that matches. */
  const needsAnswer = (f: ListFilter, complete: boolean) =>
    f.query.trim() !== "" || (!complete && (f.labels.length > 0 || f.priorityFirst));

  function askAnswer(projectId: string, kind: GithubKind, f: ListFilter, cursor?: string) {
    const key = listKey(projectId, kind, f);
    const mine = (asks.get(key) ?? 0) + 1;
    asks.set(key, mine);
    if (cursor === undefined) setAnswer(key, { state: "loading", message: undefined, more: undefined });
    else setAnswer(key, { more: { state: "loading" } });
    conn
      .request("github.list", {
        project_id: projectId,
        kind,
        closed: f.closed,
        query: searchOf(f),
        ...(f.priorityFirst ? { priority_first: true } : {}),
        ...(cursor === undefined ? {} : { cursor }),
      })
      .then(
        (page) => {
          if (asks.get(key) !== mine) return;
          const hits = page.items.map((summary) => summary.number);
          const before = cursor === undefined ? [] : (answers()[key]?.hits ?? []);
          batch(() => {
            merge(projectId, kind, page.items);
            setAnswer(key, { state: "ready", known: true, hits: [...before, ...hits], cursor: page.cursor, more: undefined });
          });
          if (cursor !== undefined) return;
          fetched.set(key, Date.now());
          for (const s of page.items.slice(0, AHEAD_ROWS)) fetchAhead(projectId, s.kind, s.number);
        },
        (error: unknown) => {
          if (asks.get(key) !== mine) return;
          const message = messageOf(error);
          if (cursor === undefined) setAnswer(key, { state: "failed", message });
          else setAnswer(key, { more: { state: "failed", message } });
        },
      );
  }

  /** Every known item the filter lets through, in its order. */
  function matching(projectId: string, kind: GithubKind, f: ListFilter): GithubSummary[] {
    const all = known(projectId, kind);
    const hits = f.query.trim() === "" ? [] : (answers()[listKey(projectId, kind, f)]?.hits ?? []);
    if (inSearchLanguage(f.query))
      return hits.flatMap((number) => all.get(number) ?? []).filter((summary) => isClosed(summary) === f.closed);
    const named = new Set(hits);
    const words = wordsOf(f);
    const found = [...all.values()].filter((summary) => {
      if (isClosed(summary) !== f.closed) return false;
      if (!f.labels.every((name) => summary.labels.some((label) => label.name === name))) return false;
      if (named.has(summary.number)) return true;
      const title = summary.title.toLowerCase();
      return words.every((word) => title.includes(word));
    });
    return found.sort((a, b) => (f.priorityFirst ? rank(a) - rank(b) : 0) || newestFirst(a, b));
  }

  /** A search or the label itself asks for the rare ones, so only a list without either folds them. */
  const folds = (kind: GithubKind, f: ListFilter) =>
    kind === "issue" && !f.closed && f.query.trim() === "" && !f.labels.some((name) => name.toLowerCase() === RARE);

  /** What the filter lets through as the list shows it: the rare ones last, or only counted while folded. */
  function laidOut(projectId: string, kind: GithubKind, f: ListFilter) {
    const all = matching(projectId, kind, f);
    if (!folds(kind, f)) return { rows: all, rare: 0, open: false };
    const rare = all.filter(isRare);
    const others = all.filter((summary) => !isRare(summary));
    const open = unfolded().has(pairKey(projectId, kind));
    return { rows: open ? [...others, ...rare] : others, rare: rare.length, open };
  }

  function list(projectId: string, kind: GithubKind): List | undefined {
    const f = filter(projectId, kind);
    const now = readings()[readingKey(projectId, kind, f.closed)];
    if (now === undefined) return undefined;
    const key = listKey(projectId, kind, f);
    const { rows: found, rare, open } = laidOut(projectId, kind, f);
    const room = shown()[key] ?? ROWS;
    const others = open ? found.length - rare : found.length;
    // Until a project is read once, each page would change the count and move the line.
    const held = rare > 0 && !open && now.going && !now.complete && !readFrom.has(readingKey(projectId, kind, f.closed));
    const rows = {
      items: found.slice(0, Math.min(room, others)),
      // Under rows still to come, the line would move away from the pointer.
      ...(rare > 0 && !held && room >= others ? { folded: { count: rare, atLeast: !now.complete, open, items: found.slice(others, room) } } : {}),
    };
    const coming: List["more"] = held && now.known ? { state: "loading" } : undefined;
    if (needsAnswer(f, now.complete)) {
      const { state, message, known, more } = answers()[key] ?? { state: "loading", known: false };
      return { state, message, known, more: found.length > room ? undefined : (more ?? coming), ...rows };
    }
    const more: List["more"] =
      now.stopped !== undefined && room >= found.length
        ? { state: "failed", message: now.stopped.message }
        : now.going && now.known && !now.complete && now.state === "ready" && room > Math.max(found.length, ROWS)
          ? { state: "loading" }
          : found.length > room
            ? undefined
            : coming;
    return { state: now.state, message: now.message, known: now.known, more, ...rows };
  }

  /** Asks for what a list lacks: on a change of filter only what is not fresh, on Refresh everything. */
  function ask(projectId: string, kind: GithubKind, why: "filter" | "open" | "refresh") {
    const f = filter(projectId, kind);
    const key = readingKey(projectId, kind, f.closed);
    const answer = listKey(projectId, kind, f);
    if (why === "refresh") void read(projectId, kind, f.closed, true);
    else if (readings()[key]?.going === true) {
      if (why === "open") again.add(key);
    } else if (why === "open" || readings()[key]?.state === "failed" || !freshNow(key)) void read(projectId, kind, f.closed);
    if (!needsAnswer(f, readings()[key]?.complete === true)) {
      for (const s of list(projectId, kind)?.items.slice(0, AHEAD_ROWS) ?? []) fetchAhead(projectId, s.kind, s.number);
      return;
    }
    const state = answers()[answer]?.state;
    if (why !== "filter" || state === "failed" || (state !== "loading" && !freshNow(answer))) askAnswer(projectId, kind, f);
  }

  return {
    filter,
    setFilter(projectId: string, kind: GithubKind, next: ListFilter) {
      batch(() => {
        setFilters((now) => ({ ...now, [pairKey(projectId, kind)]: next }));
        ask(projectId, kind, "filter");
      });
    },
    list,
    open: (projectId: string, kind: GithubKind) => ask(projectId, kind, "open"),
    refresh: (projectId: string, kind: GithubKind) => ask(projectId, kind, "refresh"),
    more(projectId: string, kind: GithubKind) {
      const f = filter(projectId, kind);
      const key = listKey(projectId, kind, f);
      const now = readings()[readingKey(projectId, kind, f.closed)];
      if (now === undefined) return;
      const found = laidOut(projectId, kind, f).rows.length;
      const room = shown()[key] ?? ROWS;
      if (found > room) showMore(key);
      else if (needsAnswer(f, now.complete)) {
        const answer = answers()[key];
        if (answer?.cursor === undefined || answer.state !== "ready" || answer.more?.state === "loading") return;
        if (found === room) showMore(key);
        askAnswer(projectId, kind, f, answer.cursor);
      } else if (now.stopped !== undefined || (now.going && now.known && !now.complete)) {
        if (found === room) showMore(key);
        if (now.stopped !== undefined) resume(projectId, kind, f.closed, now.stopped);
      }
    },
    /** Opens the rare issues in place, or folds them again. */
    fold(projectId: string, kind: GithubKind, away: boolean) {
      const pair = pairKey(projectId, kind);
      batch(() => {
        setUnfolded((now) => new Set(away ? [...now].filter((one) => one !== pair) : [...now, pair]));
        // The others may fill the rows shown, which would leave none for these.
        if (!away) showMore(listKey(projectId, kind, filter(projectId, kind)));
      });
    },
    /** What the list shown is, to keep its scroll by. */
    keyOf: (projectId: string, kind: GithubKind) => listKey(projectId, kind, filter(projectId, kind)),
    find: (projectId: string, kind: GithubKind, number: number) => known(projectId, kind).get(number),
    /** Takes in an item made here, which GitHub's search may not show yet. */
    add(projectId: string, summary: GithubSummary) {
      moved.set(itemKey(projectId, summary.kind, summary.number), Date.now());
      merge(projectId, summary.kind, [summary]);
    },
    /** Forgets an item that is gone from the project. */
    remove: (projectId: string, kind: GithubKind, number: number) => merge(projectId, kind, [], (s) => s.number === number),
    /** Every open item known, whatever the filter shows, newest first. */
    everyOpen: (projectId: string, kind: GithubKind) => [...known(projectId, kind).values()].filter((s) => !isClosed(s)).sort(newestFirst),
    /** Every item known, the open ones first and each half newest first. */
    every: (projectId: string, kind: GithubKind) =>
      [...known(projectId, kind).values()].sort((a, b) => Number(isClosed(a)) - Number(isClosed(b)) || newestFirst(a, b)),
    /** Takes in items read apart from any list. */
    take: (projectId: string, kind: GithubKind, fresh: GithubSummary[]) => merge(projectId, kind, fresh),
    readOpen: (projectId: string, kind: GithubKind) => void read(projectId, kind, false),
    /** Changes an item in its project's lists; another project's #12 is another item. */
    change(projectId: string, kind: GithubKind, number: number, change: (summary: GithubSummary) => GithubSummary) {
      const old = known(projectId, kind).get(number);
      if (old === undefined) return;
      const next = change(old);
      if (isClosed(next) !== isClosed(old)) moved.set(itemKey(projectId, kind, number), Date.now());
      setItems((now) => ({ ...now, [pairKey(projectId, kind)]: new Map(now[pairKey(projectId, kind)]).set(number, next) }));
    },
  };
}
