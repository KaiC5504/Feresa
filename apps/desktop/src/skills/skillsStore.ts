import { createEffect, createRoot, createSignal, on, type Signal } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import type { SkillApproveParams } from "../protocol/SkillApproveParams";
import type { SkillProposal } from "../protocol/SkillProposal";
import { messageOf } from "../state/app";

export type SkillEntry =
  | { state: "loading" }
  | { state: "ready"; skill: SkillProposal }
  | { state: "gone" }
  | { state: "failed"; message: string };

export type SkillsStore = {
  /** The proposal as the core last told it, read from the core the first time it is asked for. */
  entry(id: string): SkillEntry;
  reload(id: string): void;
  approve(params: SkillApproveParams): Promise<void>;
  reject(id: string): Promise<void>;
  reviewAgain(id: string): Promise<void>;
};

const stores = new WeakMap<Connection, SkillsStore>();

/** One store per connection, so a card keeps what it knows while its row comes and goes. */
export function skillsOf(conn: Connection): SkillsStore {
  let store = stores.get(conn);
  if (store === undefined) {
    store = createSkillsStore(conn);
    stores.set(conn, store);
  }
  return store;
}

function createSkillsStore(conn: Connection): SkillsStore {
  const slots = new Map<string, Signal<SkillEntry>>();

  function slot(id: string): Signal<SkillEntry> {
    let found = slots.get(id);
    if (found === undefined) {
      found = createSignal<SkillEntry>({ state: "loading" });
      slots.set(id, found);
      void load(id);
    }
    return found;
  }

  function keep(skill: SkillProposal) {
    const [entry, setEntry] = slots.get(skill.id) ?? [];
    const now = entry?.();
    // Replies and events can cross on the way; the newer version wins whichever lands last.
    if (now?.state === "ready" && now.skill.revision > skill.revision) return;
    setEntry?.({ state: "ready", skill });
  }

  async function load(id: string) {
    try {
      keep(await conn.request("skill.get", { skill_id: id }));
    } catch (error) {
      const [entry, setEntry] = slots.get(id)!;
      if (entry().state === "ready") return;
      setEntry(
        error instanceof RpcFailure && error.code === "not_found"
          ? { state: "gone" }
          : { state: "failed", message: messageOf(error) },
      );
    }
  }

  async function act(id: string, call: Promise<SkillProposal>) {
    try {
      keep(await call);
    } catch (error) {
      // Decided or changed elsewhere: read what it is now, so the card stops offering it.
      void load(id);
      throw error;
    }
  }

  conn.on("skill.changed", keep);
  // Changes made while the core was away, as across its restart, sent no event this window saw.
  createRoot(() =>
    createEffect(
      on(conn.state, (now, before) => {
        if (now === "open" && before !== undefined && before !== "open") for (const id of slots.keys()) void load(id);
      }),
    ),
  );

  return {
    entry: (id) => slot(id)[0](),
    reload(id) {
      slot(id)[1]({ state: "loading" });
      void load(id);
    },
    approve: (params) => act(params.skill_id, conn.request("skill.approve", params)),
    reject: (id) => act(id, conn.request("skill.reject", { skill_id: id })),
    reviewAgain: (id) => act(id, conn.request("skill.review", { skill_id: id })),
  };
}
