import { untrack } from "solid-js";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import type { Worked } from "../protocol/Worked";
import { rowsOf, type Rows } from "./runs";
import type { ThreadStore } from "./threadStore";

/** What followed one of the owner's messages, up to the next one. */
export type Turn = {
  /** The owner's message; missing while it is among the items not loaded yet. */
  message?: string;
  /** The last thing in it, which an old turn's time is counted to. */
  last?: string;
  /** The agent is at it. */
  live: boolean;
  /** It holds something besides the answer and the cards. */
  folds: boolean;
};

export type TurnRows = Rows & {
  /** The line under each message, by its row key. */
  turns: Map<string, Turn>;
  /** The turn line that each folded-away item is behind. */
  hiddenIn: Map<string, string>;
  /** The last thing the agent said in each finished turn. */
  replies: Set<string>;
};

const FIRST_TURN = "turn:first";
const keyOf = (message: string | undefined) => (message === undefined ? FIRST_TURN : `turn:${message}`);

/** What the owner answers or acts on, which no fold takes away. */
const CARDS = new Set<ItemBody["type"]>([
  "user_message",
  "approval",
  "question",
  "plan_proposal",
  "issue_draft",
  "issue_batch",
  "skill_card",
  "safe_to_remove",
  "delete_ask",
]);

export function turnOpen(store: ThreadStore, key: string) {
  return store.local(key, "turnOpen", false);
}

function workedOn(store: ThreadStore, message: string | undefined): Worked | undefined {
  const body = message === undefined ? undefined : store.item(message)().body;
  return body?.type === "user_message" ? body.worked : undefined;
}

/** What stays when a finished turn is folded: its answers, the cards, and what went wrong at the end. */
function kept(items: Item[], worked: Worked | undefined): Set<string> {
  const out = new Set<string>();
  const cutShort = worked?.outcome === "stopped" || worked?.outcome === "failed";
  const answered = new Set<string | undefined>();
  let trailing = true;
  let stepsAfter = false;
  // A question's own lead-in: the text right before it.
  let leadsIn = false;
  for (let i = items.length - 1; i >= 0; i--) {
    const { id, turn_id, body } = items[i]!;
    if (CARDS.has(body.type)) {
      out.add(id);
      leadsIn = body.type === "question" || body.type === "plan_proposal";
      trailing = false;
      continue;
    }
    switch (body.type) {
      case "assistant_text": {
        const answer = !answered.has(turn_id) && !(cutShort && stepsAfter && answered.size === 0);
        if (answer || leadsIn) out.add(id);
        answered.add(turn_id);
        trailing = false;
        break;
      }
      case "notice":
        if (trailing || body.kind === "compaction" || body.kind === "info") out.add(id);
        else if (body.kind === "error" && worked?.outcome !== "completed") out.add(id);
        continue;
      case "thinking":
        continue;
      case "subagent":
        if (body.status === "running") out.add(id);
        break;
    }
    if (body.type !== "assistant_text") stepsAfter = true;
    trailing = false;
    leadsIn = false;
  }
  return out;
}

/**
 * The chat's rows: under each of the owner's messages a line with the time the agent worked on it, and a
 * finished turn folded behind that line, all but its answer and its cards. `running` is whether the agent
 * works, which leaves the last turn as it is.
 */
export function turnRows(store: ThreadStore, ids: string[], running: boolean): TurnRows {
  const rows: TurnRows = { keys: [], runs: new Map(), rowOf: new Map(), turns: new Map(), hiddenIn: new Map(), replies: new Set() };
  const list = (part: string[]) => {
    const found = rowsOf(part, store.kindOf);
    rows.keys.push(...found.keys);
    for (const [key, run] of found.runs) rows.runs.set(key, run);
    for (const [id, key] of found.rowOf) rows.rowOf.set(id, key);
  };

  function close(message: string | undefined, part: string[], end: boolean) {
    if (message !== undefined) list([message]);
    const live = running && end;
    const reply = live ? undefined : part.findLast((id) => store.kindOf(id) === "assistant_text");
    if (reply !== undefined) rows.replies.add(reply);
    // Before the first message there is nothing to fold behind, unless it is just not loaded yet.
    if (message === undefined && (part.length === 0 || !store.hasOlder())) return list(part);
    const worked = workedOn(store, message);
    let past = part;
    if (live) {
      // Woken by a background agent, it leaves what it had finished before folded.
      const since = worked?.outcome === "completed" ? worked.since_ms : undefined;
      const begun = since === undefined ? 0 : part.findIndex((id) => untrack(store.item(id)).at_ms >= since);
      past = part.slice(0, begun === -1 ? undefined : begun);
    }
    const stays = kept(past.map((id) => store.item(id)()), worked);
    const hidden = past.filter((id) => !stays.has(id));
    if (!live && worked === undefined && hidden.length === 0) return list(part);
    const key = keyOf(message);
    rows.keys.push(key);
    rows.turns.set(key, { message, last: part.at(-1), live, folds: hidden.length > 0 });
    if (hidden.length === 0 || turnOpen(store, key)[0]()) return list(part);
    for (const id of hidden) {
      rows.rowOf.set(id, key);
      rows.hiddenIn.set(id, key);
    }
    list(part.filter((id) => !rows.hiddenIn.has(id)));
  }

  let message: string | undefined;
  let part: string[] = [];
  for (const id of ids) {
    if (store.kindOf(id) !== "user_message") {
      part.push(id);
      continue;
    }
    if (message !== undefined || part.length > 0) close(message, part, false);
    message = id;
    part = [];
  }
  close(message, part, true);
  return rows;
}
