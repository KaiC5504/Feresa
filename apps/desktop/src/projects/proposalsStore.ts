import type { Connection } from "../client/connection";
import { perConnection } from "../client/watch";
import { createEntries } from "../drafts/entries";
import type { ProjectCreateParams } from "../protocol/ProjectCreateParams";
import type { ProjectProposal } from "../protocol/ProjectProposal";

/** One store per connection, so a card keeps what it knows while its row comes and goes. */
export const proposalsOf = perConnection(createProposalsStore);

function createProposalsStore(conn: Connection) {
  const { keep, entry, load, reload, act } = createEntries<ProjectProposal>(conn, (id) =>
    conn.request("project.proposal", { proposal_id: id }),
  );
  conn.on("project.proposal_changed", keep);
  return {
    entry,
    reload,
    /** Reads which files are in the chat's folder now, which no event tells of. */
    refresh: (id: string) => void load(id),
    create: (params: ProjectCreateParams) => act(params.proposal_id, conn.request("project.create", params)),
    dismiss: (id: string) => act(id, conn.request("project.dismiss", { proposal_id: id })),
  };
}
