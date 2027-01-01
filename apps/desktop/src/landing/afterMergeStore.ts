import type { Connection } from "../client/connection";
import { perConnection } from "../client/watch";
import { createEntries } from "../drafts/entries";
import type { AfterMerge } from "../protocol/AfterMerge";

/** One store per connection, so a card keeps what it knows while its row comes and goes. */
export const afterMergeOf = perConnection(createAfterMergeStore);

function createAfterMergeStore(conn: Connection) {
  const { keep, entry, reload, act } = createEntries<AfterMerge>(conn, (id) => conn.request("after_merge.get", { id }));
  conn.on("after_merge.changed", keep);
  return {
    entry,
    reload,
    decide: (id: string, approve: boolean) => act(id, conn.request("after_merge.decide", { id, approve })),
  };
}
