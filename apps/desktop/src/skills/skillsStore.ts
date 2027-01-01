import { createRoot, createSignal } from "solid-js";
import type { Connection } from "../client/connection";
import { onReopened, perConnection } from "../client/watch";
import { createEntries } from "../drafts/entries";
import type { SkillApproveParams } from "../protocol/SkillApproveParams";
import type { SkillLockSetParams } from "../protocol/SkillLockSetParams";
import type { SkillLockState } from "../protocol/SkillLockState";
import type { SkillProposal } from "../protocol/SkillProposal";
import { messageOf } from "../state/app";

/** One store per connection, so a card keeps what it knows while its row comes and goes. */
export const skillsOf = perConnection(createSkillsStore);

function createSkillsStore(conn: Connection) {
  const { keep, entry, reload, act } = createEntries<SkillProposal>(conn, (id) => conn.request("skill.get", { skill_id: id }));
  conn.on("skill.changed", keep);

  /** The skill lock as it was last told, or why it cannot be read; neither while that is under way. */
  const [lock, setLock] = createSignal<{ value?: SkillLockState; problem?: string }>({});
  let asks = 0;
  async function readLock() {
    const mine = ++asks;
    try {
      const value = await conn.request("skill.lock", {});
      if (mine === asks) setLock({ value });
    } catch (error) {
      if (mine === asks && lock().value === undefined) setLock({ problem: messageOf(error) });
    }
  }
  createRoot(() =>
    onReopened(conn, () => {
      if (asks > 0) void readLock();
    }),
  );
  /** A wrong PIN counts, and may have locked it. */
  const readAfter = (error: unknown): never => {
    void readLock();
    throw error;
  };

  return {
    entry,
    reload,
    /** Read the first time it is asked for. */
    lock() {
      if (asks === 0) void readLock();
      return lock();
    },
    readLock,
    async setLock(params: SkillLockSetParams) {
      const value = await conn.request("skill.set_lock", params).catch(readAfter);
      // An answer still on its way is from before this.
      asks++;
      setLock({ value });
    },
    approve: (params: SkillApproveParams) => act(params.skill_id, conn.request("skill.approve", params)).catch(readAfter),
    reject: (id: string) => act(id, conn.request("skill.reject", { skill_id: id })),
    reviewAgain: (id: string) => act(id, conn.request("skill.review", { skill_id: id })),
  };
}

export type SkillsStore = ReturnType<typeof createSkillsStore>;
