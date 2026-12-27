import { type Accessor, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import { draftsOf } from "../drafts/draftsStore";
import type { Item } from "../protocol/Item";
import { skillsOf } from "../skills/skillsStore";
import type { ThreadStore } from "./threadStore";

/** A card in the chat the owner has not decided on. `itemId` is its place in the chat. */
export type WaitingCard = { itemId: string; kind: "draft" | "skill"; id: string; title: string };

const sameIds = (a: string[], b: string[]) => a.length === b.length && a.every((id, i) => id === b[i]);

/**
 * The drafts not posted and the skills not decided on in the whole chat, oldest first. The core names
 * those before the first message loaded; the rest are read from the chat itself.
 */
export function createWaitingCards(store: ThreadStore, conn: Connection): Accessor<WaitingCard[]> {
  const drafts = draftsOf(conn);
  const skills = skillsOf(conn);

  const loaded = createMemo(
    () => {
      const found: string[] = [];
      const look = (ids: string[]) => {
        for (const id of ids) {
          const kind = store.kindOf(id);
          if (kind === "issue_draft" || kind === "skill_card") found.push(id);
          else if (kind === "subagent") look(store.children(id)());
        }
      };
      look(store.ids());
      return found;
    },
    [],
    { equals: sameIds },
  );

  const [older, setOlder] = createSignal<Item[]>([]);
  const first = createMemo(() => store.ids()[0]);
  createEffect(() => {
    first();
    if (store.phase() !== "ready" || conn.state() !== "open") return;
    if (!store.hasOlder()) return setOlder([]);
    let left = false;
    onCleanup(() => (left = true));
    conn.request("thread.cards", { thread_id: store.thread()!.id }).then(
      (cards) => {
        if (!left) setOlder(cards.filter((card) => !loaded().includes(card.id)));
      },
      // A core of an older version on another device: the cards loaded here still show.
      () => {},
    );
  });

  const cardOf = ({ id: itemId, body }: Item): WaitingCard[] => {
    if (body.type === "issue_draft" && body.draft_id !== undefined) {
      const entry = drafts.entry(body.draft_id);
      if (entry.state === "ready" && entry.draft.state === "draft")
        return [{ itemId, kind: "draft", id: body.draft_id, title: entry.draft.title }];
    }
    if (body.type === "skill_card" && body.skill_id !== undefined) {
      const entry = skills.entry(body.skill_id);
      if (entry.state === "ready" && entry.skill.state === "open")
        return [{ itemId, kind: "skill", id: body.skill_id, title: entry.skill.name }];
    }
    return [];
  };

  return createMemo(() => {
    if (store.phase() !== "ready") return [];
    const here = loaded();
    const before = older().filter((card) => !here.includes(card.id));
    return [...before, ...here.map((id) => store.item(id)())].flatMap(cardOf);
  });
}
