import type { Connection } from "../client/connection";
import { perConnection } from "../client/watch";
import { createEntries } from "../drafts/entries";
import type { SkillApproveParams } from "../protocol/SkillApproveParams";
import type { SkillProposal } from "../protocol/SkillProposal";

/** One store per connection, so a card keeps what it knows while its row comes and goes. */
export const skillsOf = perConnection(createSkillsStore);

function createSkillsStore(conn: Connection) {
  const { keep, entry, reload, act } = createEntries<SkillProposal>(conn, (id) => conn.request("skill.get", { skill_id: id }));
  conn.on("skill.changed", keep);
  return {
    entry,
    reload,
    approve: (params: SkillApproveParams) => act(params.skill_id, conn.request("skill.approve", params)),
    reject: (id: string) => act(id, conn.request("skill.reject", { skill_id: id })),
    reviewAgain: (id: string) => act(id, conn.request("skill.review", { skill_id: id })),
  };
}

export type SkillsStore = ReturnType<typeof createSkillsStore>;
