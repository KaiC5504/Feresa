import { type Accessor, createEffect, createRoot, createSignal, on } from "solid-js";
import type { Connection } from "../client/connection";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { WorkThrough } from "../protocol/WorkThrough";
import { createJournal } from "../state/journal";

export type WorkThroughs = {
  /** What Claude works through in each project; undefined until the core has said. */
  all: Accessor<ReadonlyMap<string, WorkThrough> | undefined>;
  issues(projectId: string): Promise<GithubSummary[]>;
  start(projectId: string, issues: number[], atOnce: number): Promise<void>;
  stop(projectId: string): Promise<void>;
  clear(projectId: string): Promise<void>;
};

const stores = new WeakMap<Connection, WorkThroughs>();

export function workThroughsOf(conn: Connection): WorkThroughs {
  let store = stores.get(conn);
  if (store === undefined) {
    store = createWorkThroughs(conn);
    stores.set(conn, store);
  }
  return store;
}

function createWorkThroughs(conn: Connection): WorkThroughs {
  const [all, setAll] = createSignal<ReadonlyMap<string, WorkThrough>>();
  const journal = createJournal();

  const set = (projectId: string, now: WorkThrough | undefined) => {
    journal.touch(projectId);
    setAll((before) => {
      const next = new Map(before);
      if (now === undefined) next.delete(projectId);
      else next.set(projectId, now);
      return next;
    });
  };

  async function load() {
    const mark = journal.now();
    try {
      const reply = await conn.request("work_through.list", {});
      const touched = journal.since(mark);
      setAll((before) => {
        const next = new Map(reply.map((now) => [now.project_id, now]));
        for (const id of new Set([...next.keys(), ...(before?.keys() ?? [])])) {
          if (!touched(id)) continue;
          const mine = before?.get(id);
          if (mine === undefined) next.delete(id);
          else next.set(id, mine);
        }
        return next;
      });
    } catch {
      // It is asked again once the core is back.
    }
  }

  conn.on("work_through.changed", ({ project_id, now }) => set(project_id, now));
  createRoot(() =>
    createEffect(
      on(conn.state, (now, before) => {
        if (now === "open" && before !== "open") void load();
      }),
    ),
  );

  return {
    all,
    issues: (projectId) => conn.request("work_through.issues", { project_id: projectId }),
    async start(projectId, issues, atOnce) {
      set(projectId, await conn.request("work_through.start", { project_id: projectId, issues, at_once: atOnce }));
    },
    async stop(projectId) {
      await conn.request("work_through.stop", { project_id: projectId });
    },
    async clear(projectId) {
      await conn.request("work_through.clear", { project_id: projectId });
      set(projectId, undefined);
    },
  };
}

/** How the owner last set it up in a project. `ticked` holds the issues ticked by hand, as low ones start without. */
export type Picks = { label?: string; atOnce: number; unticked: number[]; ticked: number[] };

const picksKey = (projectId: string) => `feresa.workThrough.${projectId}`;

export function picksOf(projectId: string): Picks {
  try {
    const { label, atOnce, unticked, ticked } = JSON.parse(localStorage.getItem(picksKey(projectId)) ?? "{}") as Partial<Picks>;
    return {
      ...(typeof label === "string" ? { label } : {}),
      atOnce: atOnce === 2 || atOnce === 3 ? atOnce : 1,
      unticked: Array.isArray(unticked) ? unticked : [],
      ticked: Array.isArray(ticked) ? ticked : [],
    };
  } catch {
    return { atOnce: 1, unticked: [], ticked: [] };
  }
}

export const keepPicks = (projectId: string, picks: Picks) =>
  localStorage.setItem(picksKey(projectId), JSON.stringify(picks));
