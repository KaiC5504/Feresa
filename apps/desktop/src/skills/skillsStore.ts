import { createRoot, createSignal, type Signal } from "solid-js";
import type { Connection } from "../client/connection";
import { onReopened, perConnection } from "../client/watch";
import { type Entry, unread } from "../drafts/ProposalCard";
import type { SkillApproveParams } from "../protocol/SkillApproveParams";
import type { SkillProposal } from "../protocol/SkillProposal";

/** One store per connection, so a card keeps what it knows while its row comes and goes. */
export const skillsOf = perConnection(createSkillsStore);

function createSkillsStore(conn: Connection) {
  const slots = new Map<string, Signal<Entry<SkillProposal>>>();

  function slot(id: string): Signal<Entry<SkillProposal>> {
    let found = slots.get(id);
    if (found === undefined) {
      found = createSignal<Entry<SkillProposal>>({ state: "loading" });
      slots.set(id, found);
      void load(id);
    }
    return found;
  }

  function keep(skill: SkillProposal) {
    const [entry, setEntry] = slots.get(skill.id) ?? [];
    const now = entry?.();
    // Replies and events can cross on the way; the newer version wins whichever lands last.
    if (now?.state === "ready" && now.value.revision > skill.revision) return;
    setEntry?.({ state: "ready", value: skill });
  }

  async function load(id: string) {
    try {
      keep(await conn.request("skill.get", { skill_id: id }));
    } catch (error) {
      const [entry, setEntry] = slots.get(id)!;
      if (entry().state === "ready") return;
      setEntry(unread(error));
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
    onReopened(conn, () => {
      for (const id of slots.keys()) void load(id);
    }),
  );

  return {
    /** The proposal as the core last told it, read from the core the first time it is asked for. */
    entry: (id: string) => slot(id)[0](),
    reload(id: string) {
      slot(id)[1]({ state: "loading" });
      void load(id);
    },
    approve: (params: SkillApproveParams) => act(params.skill_id, conn.request("skill.approve", params)),
    reject: (id: string) => act(id, conn.request("skill.reject", { skill_id: id })),
    reviewAgain: (id: string) => act(id, conn.request("skill.review", { skill_id: id })),
  };
}

export type SkillsStore = ReturnType<typeof createSkillsStore>;
