import { createEffect, createRoot, createSignal, on } from "solid-js";
import type { Connection } from "../client/connection";
import { perConnection } from "../client/watch";
import type { WorkThrough } from "../protocol/WorkThrough";
import type { WorkThroughPickParams } from "../protocol/WorkThroughPickParams";
import { withEntry } from "../state/collections";
import { createJournal } from "../state/journal";
import { readStored } from "../state/stored";

export const workThroughsOf = perConnection(createWorkThroughs);

function createWorkThroughs(conn: Connection) {
  const [all, setAll] = createSignal<ReadonlyMap<string, WorkThrough>>();
  const journal = createJournal();

  const set = (projectId: string, now: WorkThrough | undefined) => {
    journal.touch(projectId);
    setAll((before) => withEntry(before, projectId, now));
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
    /** What Claude works through in each project; undefined until the core has said. */
    all,
    issues: (projectId: string) => conn.request("work_through.issues", { project_id: projectId }),
    async start(projectId: string, issues: number[], atOnce: number) {
      set(projectId, await conn.request("work_through.start", { project_id: projectId, issues, at_once: atOnce }));
    },
    /** Has Claude pick; what it picked comes with `work_through.changed`. */
    async pick(projectId: string, asked: Omit<WorkThroughPickParams, "project_id">) {
      set(projectId, await conn.request("work_through.pick", { project_id: projectId, ...asked }));
    },
    async startPicked(projectId: string, issues: number[]) {
      set(projectId, await conn.request("work_through.start_picked", { project_id: projectId, issues }));
    },
    async stop(projectId: string) {
      await conn.request("work_through.stop", { project_id: projectId });
    },
    async clear(projectId: string) {
      await conn.request("work_through.clear", { project_id: projectId });
      set(projectId, undefined);
    },
  };
}

export type WorkThroughs = ReturnType<typeof createWorkThroughs>;

export const HOW_MANY = [3, 5, 10, "stop"] as const;
export type HowMany = (typeof HOW_MANY)[number];

/** How the owner last set it up in a project. `ticked` holds the issues ticked by hand, as low ones start without. */
export type Picks = {
  by: "claude" | "me";
  howMany: HowMany;
  label?: string;
  atOnce: number;
  unticked: number[];
  ticked: number[];
};

const picksKey = (projectId: string) => `feresa.workThrough.${projectId}`;

export function picksOf(projectId: string): Picks {
  const { by, howMany, label, atOnce, unticked, ticked } = readStored<Partial<Picks>>(picksKey(projectId), {});
  return {
    by: by === "me" ? "me" : "claude",
    howMany: HOW_MANY.find((many) => many === howMany) ?? 5,
    ...(typeof label === "string" ? { label } : {}),
    atOnce: atOnce === 2 || atOnce === 3 ? atOnce : 1,
    unticked: Array.isArray(unticked) ? unticked : [],
    ticked: Array.isArray(ticked) ? ticked : [],
  };
}

export const keepPicks = (projectId: string, picks: Picks) =>
  localStorage.setItem(picksKey(projectId), JSON.stringify(picks));
