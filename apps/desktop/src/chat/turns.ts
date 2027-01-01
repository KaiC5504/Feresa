import { untrack } from "solid-js";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import type { Worked } from "../protocol/Worked";
import type { NewState, Said } from "./news";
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
  /** It holds something besides the answers and the cards. */
  folds: boolean;
  /** The time of its first answer in sight, unless that one has a line of its own. */
  at?: number;
  /** Its first answer comes right under it with a line of its own. */
  bare: boolean;
};

/** The line above an answer, with its time. */
export type AnswerMark = { at: number; state?: NewState; place: "first" | "next" };

export type TurnRows = Rows & {
  /** The line under each message, by its row key. */
  turns: Map<string, Turn>;
  /** The last thing the agent said in each finished turn. */
  replies: Set<string>;
  /** The answers with a line above them. */
  marks: Map<string, AnswerMark>;
  /** Every finished answer, folded ones too, oldest first. */
  said: Said[];
  /** The new ones, and those no fold takes away under the reader. */
  held: Set<string>;
};

/** What the rows need to know of the reader. */
export type Reader = {
  stateOf(said: Said): NewState | undefined;
  /** Answers that stay in sight though they are not new any more. */
  held: ReadonlySet<string>;
  /** Answers that had a line of their own, which they keep: the text under it would move as it goes. */
  lined: { has(id: string): boolean };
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
  "project_card",
  "after_merge_card",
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

/** A last answer shorter than this says little by itself, such as "The update is staged". */
const SHORT = 600;
const LONGER = 1.5;

/**
 * Of several answers to one message, those that stay when it is folded: the first, which answers the
 * owner, the last, and with a short last one the nearest before it that says more.
 */
function chosen(answers: Item[]): Item[] {
  const length = ({ body }: Item) => (body.type === "assistant_text" ? body.text.length : 0);
  const last = answers.at(-1);
  if (last === undefined) return [];
  const longer = length(last) < SHORT ? answers.findLast((one) => length(one) >= LONGER * length(last)) : undefined;
  return answers.filter((one) => one === answers[0] || one === last || one === longer);
}

/** The answers in a finished turn, and what else stays when it is folded: the cards, and what went wrong at the end. */
function kept(items: Item[], worked: Worked | undefined): { answers: Item[]; stays: Set<string> } {
  const out = new Set<string>();
  const answers: Item[] = [];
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
        if (answer) answers.unshift(items[i]!);
        if (leadsIn) out.add(id);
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
  return { answers, stays: out };
}

/**
 * The chat's rows: under each of the owner's messages a line with the time the agent worked on it, and a
 * finished turn folded behind that line, all but its answers and its cards. `running` is whether the agent
 * works, which leaves the last turn as it is.
 */
export function turnRows(store: ThreadStore, ids: string[], running: boolean, reader: Reader): TurnRows {
  const rows: TurnRows = {
    keys: [],
    runs: new Map(),
    rowOf: new Map(),
    turns: new Map(),
    replies: new Set(),
    marks: new Map(),
    said: [],
    held: new Set(),
  };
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
    const worked = workedOn(store, message);
    let past = part;
    if (live) {
      // Woken by a background agent, it leaves what it had finished before folded.
      const since = worked?.outcome === "completed" ? worked.since_ms : undefined;
      const begun = since === undefined ? 0 : part.findIndex((id) => untrack(store.item(id)).at_ms >= since);
      past = part.slice(0, begun === -1 ? undefined : begun);
    }
    const { answers, stays } = kept(past.map((id) => store.item(id)()), worked);
    const states = new Map<string, NewState | undefined>();
    for (const { id, at_ms: at } of answers) {
      const said = { id, at };
      rows.said.push(said);
      const state = reader.stateOf(said);
      states.set(id, state);
      if (state === "new" || reader.held.has(id)) rows.held.add(id);
    }
    for (const { id } of chosen(answers)) stays.add(id);
    for (const { id } of answers) if (rows.held.has(id)) stays.add(id);

    /** Gives the answers in sight their lines; `under` is the turn's own line, which has the first one's time. */
    const show = (shown: string[], under?: Turn) => {
      const inSight = new Set(shown);
      const seen = answers.filter(({ id }) => inSight.has(id));
      seen.forEach(({ id, at_ms: at }, i) => {
        const state = states.get(id);
        const first = i === 0 && shown[0] === id && under !== undefined;
        if (i > 0 || state !== undefined || reader.lined.has(id)) {
          rows.marks.set(id, { at, state, place: first ? "first" : "next" });
          if (first) under.bare = true;
        } else if (under !== undefined) under.at = at;
      });
      // What comes in now is no part of the answer above it.
      const next = live ? part[past.length] : undefined;
      if (seen.length > 0 && next !== undefined && store.kindOf(next) === "assistant_text")
        rows.marks.set(next, { at: untrack(store.item(next)).at_ms, place: "next" });
      list(shown);
    };

    const hidden = new Set(past.filter((id) => !stays.has(id)));
    // Before the first message there is nothing to fold behind, unless it is just not loaded yet.
    if (message === undefined && (part.length === 0 || !store.hasOlder())) return show(part);
    if (!live && worked === undefined && hidden.size === 0) return show(part);
    const key = keyOf(message);
    rows.keys.push(key);
    const turn: Turn = { message, last: part.at(-1), live, folds: hidden.size > 0, bare: false };
    rows.turns.set(key, turn);
    if (hidden.size === 0 || turnOpen(store, key)[0]()) return show(part, turn);
    for (const id of hidden) rows.rowOf.set(id, key);
    show(part.filter((id) => !hidden.has(id)), turn);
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
