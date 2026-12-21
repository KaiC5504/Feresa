import { type Accessor, createEffect, createRoot, createSignal, on, type Setter } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import type { DraftUpdateParams } from "../protocol/DraftUpdateParams";
import type { IssueDraft } from "../protocol/IssueDraft";
import { messageOf } from "../state/app";

export type DraftEntry =
  | { state: "loading" }
  | { state: "ready"; draft: IssueDraft }
  | { state: "gone" }
  | { state: "failed"; message: string };

export type DraftsStore = {
  /** The draft as the core last told it, read from the core the first time it is asked for. */
  entry(id: string): DraftEntry;
  /** The project's open drafts, oldest first; undefined until the core has listed them. */
  open(projectId: string): IssueDraft[] | undefined;
  listProblem(projectId: string): string | undefined;
  /** Takes a draft read elsewhere; an older version than the one held changes nothing. */
  keep(draft: IssueDraft): void;
  reload(id: string): void;
  reloadList(projectId: string): void;
  post(id: string): Promise<IssueDraft>;
  update(params: DraftUpdateParams): Promise<IssueDraft>;
  discard(id: string): Promise<IssueDraft>;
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

  const slot = <T>(map: Map<string, Slot<T>>, key: string): Slot<T> => {
    let found = map.get(key);
    if (found === undefined) {
      found = createSignal<T>();
      map.set(key, found);
    }
    return found;
  };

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
      keep(await conn.request("draft.get", { draft_id: id }));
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

  async function loadList(projectId: string) {
    const [, setList] = slot(lists, projectId);
    try {
      for (const draft of await conn.request("draft.list", { project_id: projectId })) keep(draft);
      setList({ loaded: true });
    } catch (error) {
      setList({ loaded: false, problem: messageOf(error) });
    }
  }

  async function act(id: string, call: Promise<IssueDraft>) {
    try {
      const draft = await call;
      keep(draft);
      return draft;
    } catch (error) {
      // Posted or discarded elsewhere: read what it is now, so the card stops offering it.
      if (error instanceof RpcFailure && (error.code === "conflict" || error.code === "not_found")) void load(id);
      throw error;
    }
  }

  conn.on("draft.changed", keep);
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
      return known()
        .map((id) => slot(slots, id)[0]())
        .flatMap((entry) => (entry?.state === "ready" ? [entry.draft] : []))
        .filter((draft) => draft.project_id === projectId && draft.state === "draft")
        .sort((a, b) => a.created_ms - b.created_ms);
    },
    listProblem: (projectId) => slot(lists, projectId)[0]()?.problem,
    keep,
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
  };
}
