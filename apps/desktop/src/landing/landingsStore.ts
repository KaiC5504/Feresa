import { createEffect, createRoot, createSignal } from "solid-js";
import type { Connection } from "../client/connection";
import { perConnection } from "../client/watch";
import type { Landing } from "../protocol/Landing";
import type { SessionId } from "../protocol/SessionId";

/** The pull requests that merge once their checks have passed and the commands that follow, by session. */
export const landingsOf = perConnection(createLandings);

function createLandings(conn: Connection) {
  const [landings, setLandings] = createSignal<ReadonlyMap<SessionId, Landing>>(new Map());
  conn.on("landing.changed", ({ session_id, now }) =>
    setLandings((before) => {
      const next = new Map(before);
      if (now === undefined) next.delete(session_id);
      else next.set(session_id, now);
      return next;
    }),
  );
  createRoot(() =>
    createEffect(() => {
      if (conn.state() !== "open") return;
      conn.request("landing.list", {}).then(
        (all) => setLandings(new Map(all.map((landing) => [landing.session_id, landing]))),
        // A core of an older version on another device merges nothing by itself.
        () => {},
      );
    }),
  );
  return {
    of: (session: SessionId) => landings().get(session),
    cancel: (session: SessionId) => conn.request("landing.cancel", { session_id: session }),
    /** Ends the command that runs after the merge. */
    stop: (session: SessionId) => conn.request("landing.stop", { session_id: session }),
    /** The lines that the run that started then printed; none any more once another one has ended too. */
    output: (session: SessionId, started_ms: number | undefined) => conn.request("landing.output", { session_id: session, started_ms }),
  };
}
