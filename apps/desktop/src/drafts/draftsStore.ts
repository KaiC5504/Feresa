import { type Accessor, batch, createEffect, createRoot, createSignal, on, type Setter } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import type { DraftUpdateParams } from "../protocol/DraftUpdateParams";
import type { IssueDraft } from "../protocol/IssueDraft";
import { messageOf } from "../state/app";
import { createJournal } from "../state/journal";

export type DraftEntry =
  | { state: "loading" }
  | { state: "ready"; draft: IssueDraft }
  | { state: "gone" }
  | { state: "failed"; message: string };

export type DraftsStore = {
  /** The draft as the core last told it, read from the core the first time it is asked for. */
  entry(id: string): DraftEntry;
  /**
   * The project's open drafts, oldest first; undefined until the core has listed them. Those of a
   * session on another device are left out, as the core leaves them out.
   */
  open(projectId: string): IssueDraft[] | undefined;
  listProblem(projectId: string): string | undefined;
  /** Takes a draft read elsewhere; an older version than the one held changes nothing. */
  keep(draft: IssueDraft): void;
  reload(id: string): void;
  reloadList(projectId: string): void;
  post(id: string): Promise<IssueDraft>;
  update(params: DraftUpdateParams): Promise<IssueDraft>;
  discard(id: string): Promise<IssueDraft>;
  /** Whether a card has changes to it that the core does not have yet, which posting it would leave out. */
  editing(id: string): boolean;
  setEditing(id: string, on: boolean): void;
};

const stores = new WeakMap<Connection, DraftsStore>();

/** One store per connection, so every card of a draft shows the same version of it. */
export function draftsOf(conn: Connection): DraftsStore {
  let store = stores.get(conn);
  if (store === undefined) {
    store = createDraftsStore(conn);
    stores.set(conn, store);
  }
  return store;
}

type Slot<T> = [Accessor<T | undefined>, Setter<T | undefined>];

function createDraftsStore(conn: Connection): DraftsStore {
  const slots = new Map<string, Slot<DraftEntry>>();
  const lists = new Map<string, Slot<{ loaded: boolean; problem?: string }>>();
  const [known, setKnown] = createSignal<string[]>([]);
  const asked = new Set<string>();
  const listed = new Set<string>();
  const journal = createJournal();
  const [edited, setEdited] = createSignal<readonly string[]>([]);
  const [away, setAway] = createSignal<ReadonlySet<string>>(new Set());
  const setAwayFor = (ids: string[], on: boolean) =>
    setAway((now) => {
      if (ids.every((id) => now.has(id) === on)) return now;
      const next = new Set(now);
      for (const id of ids) on ? next.add(id) : next.delete(id);
      return next;
    });

  const slot = <T>(map: Map<string, Slot<T>>, key: string): Slot<T> => {
    let found = map.get(key);
    if (found === undefined) {
      found = createSignal<T>();
      map.set(key, found);
    }
    return found;
  };

  /** The core told of the draft, so it is on this device. */
  function heard(draft: IssueDraft) {
    journal.touch(draft.id);
    batch(() => {
      setAwayFor([draft.id], false);
      keep(draft);
    });
  }

  function keep(draft: IssueDraft) {
    const [entry, setEntry] = slot(slots, draft.id);
    const now = entry();
    // Replies and events can cross on the way; the newer version wins whichever lands last.
    if (now?.state === "ready" && now.draft.updated_ms > draft.updated_ms) return;
    if (now === undefined || now.state !== "ready") setKnown((ids) => (ids.includes(draft.id) ? ids : [...ids, draft.id]));
    asked.add(draft.id);
    setEntry({ state: "ready", draft });
  }

  async function load(id: string) {
    asked.add(id);
    try {
      const draft = await conn.request("draft.get", { draft_id: id });
      batch(() => {
        // The project's list came without it: its chat can still be read, its session is on another device.
        const known = slot(slots, id)[0]()?.state === "ready";
        if (!known && slot(lists, draft.project_id)[0]()?.loaded) setAwayFor([id], true);
        keep(draft);
      });
    } catch (error) {
      const [entry, setEntry] = slot(slots, id);
      if (entry()?.state === "ready") return;
      setEntry(
        error instanceof RpcFailure && error.code === "not_found"
          ? { state: "gone" }
          : { state: "failed", message: messageOf(error) },
      );
    }
  }

  /** The project's drafts held here that were open when last read. */
  const openHeld = (projectId: string) =>
    known()
      .map((id) => slot(slots, id)[0]())
      .flatMap((entry) => (entry?.state === "ready" ? [entry.draft] : []))
      .filter((draft) => draft.project_id === projectId && draft.state === "draft");

  async function loadList(projectId: string) {
    const [, setList] = slot(lists, projectId);
    const mark = journal.now();
    try {
      const reply = await conn.request("draft.list", { project_id: projectId });
      const touched = journal.since(mark);
      batch(() => {
        const ids = reply.map((draft) => draft.id);
        const missing = openHeld(projectId).filter((draft) => !ids.includes(draft.id) && !touched(draft.id));
        setAwayFor(missing.map((draft) => draft.id), true);
        setAwayFor(ids, false);
        for (const draft of reply) keep(draft);
        setList({ loaded: true });
      });
    } catch (error) {
      setList({ loaded: false, problem: messageOf(error) });
    }
  }

  async function act(id: string, call: Promise<IssueDraft>) {
    try {
      const draft = await call;
      heard(draft);
      return draft;
    } catch (error) {
      // Posted or discarded elsewhere: read what it is now, so the card stops offering it.
      if (error instanceof RpcFailure && (error.code === "conflict" || error.code === "not_found")) void load(id);
      throw error;
    }
  }

  conn.on("draft.changed", heard);
  // A session that leaves takes its drafts along, and brings them back with it.
  const places = new Map<string, string>();
  conn.on("session.changed", ({ id, project_id, place }) => {
    const now = place?.type ?? "here";
    if (places.get(id) === now) return;
    places.set(id, now);
    if (listed.has(project_id)) void loadList(project_id);
  });
  // Changes made while the core was away, as across its restart, sent no event this window saw.
  createRoot(() =>
    createEffect(
      on(conn.state, (now, before) => {
        if (now !== "open" || before === undefined || before === "open") return;
        for (const id of asked) void load(id);
        for (const projectId of listed) void loadList(projectId);
      }),
    ),
  );

  return {
    entry(id) {
      const found = slot(slots, id)[0]();
      if (found !== undefined) return found;
      if (!asked.has(id)) void load(id);
      return { state: "loading" };
    },
    open(projectId) {
      if (!listed.has(projectId)) {
        listed.add(projectId);
        void loadList(projectId);
      }
      if (!slot(lists, projectId)[0]()?.loaded) return undefined;
      return openHeld(projectId)
        .filter((draft) => !away().has(draft.id))
        .sort((a, b) => a.created_ms - b.created_ms);
    },
    listProblem: (projectId) => slot(lists, projectId)[0]()?.problem,
    keep: heard,
    reload(id) {
      slot(slots, id)[1](undefined);
      void load(id);
    },
    reloadList(projectId) {
      listed.add(projectId);
      slot(lists, projectId)[1](undefined);
      void loadList(projectId);
    },
    post: (id) => act(id, conn.request("draft.post", { draft_id: id })),
    update: (params) => act(params.draft_id, conn.request("draft.update", params)),
    discard: (id) => act(id, conn.request("draft.discard", { draft_id: id })),
    editing: (id) => edited().includes(id),
    setEditing: (id, on) => setEdited((now) => [...now.filter((other) => other !== id), ...(on ? [id] : [])]),
  };
}
