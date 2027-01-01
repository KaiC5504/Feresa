import { type Accessor, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import { draftsOf } from "../drafts/draftsStore";
import { afterMergeOf } from "../landing/afterMergeStore";
import type { Item } from "../protocol/Item";
import { skillsOf } from "../skills/skillsStore";
import { sameIds, type ThreadStore } from "./threadStore";

/** A card in the chat the owner has not decided on. `itemId` is its place in the chat. */
export type WaitingCard = { itemId: string; kind: "approval" | "draft" | "skill" | "command"; id: string; title: string };

/** The steps that wait for the owner's OK with nothing under them in the chat but one another. */
export function asksAtEnd(store: ThreadStore): string[] {
  const at: string[] = [];
  for (const id of store.ids().toReversed()) {
    const { body } = store.item(id)();
    if (body.type !== "approval") break;
    if (body.state === "pending") at.push(id);
  }
  return at;
}

/**
 * The drafts not posted, the skills and commands not decided on and the steps that wait for the owner's OK out of
 * sight, in the whole chat, oldest first. The core names those before the first message loaded; the rest
 * are read from the chat itself.
 */
export function createWaitingCards(
  store: ThreadStore,
  conn: Connection,
  /** Whether the chat went to another device, and what it drafted with it. */
  isAway: (threadId: string) => boolean,
  /** Whether an agent's tab covers the chat. */
  covered: () => boolean,
  /** The steps at the end of the chat that are below what the owner scrolled to. */
  below: () => string[],
): Accessor<WaitingCard[]> {
  const drafts = draftsOf(conn);
  const skills = skillsOf(conn);
  const commands = afterMergeOf(conn);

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
        if (!left) setOlder(cards.filter((card) => !store.cards().includes(card.id)));
      },
      // A core of an older version on another device: the cards loaded here still show.
      () => {},
    );
  });

  /** The approvals at the end of the chat, which the owner has in front of them unless they scrolled up. */
  const inSight = createMemo(
    () => (covered() ? [] : asksAtEnd(store).filter((id) => !below().includes(id))),
    [],
    { equals: sameIds },
  );

  const cardOf = ({ id: itemId, body }: Item): WaitingCard[] => {
    if (body.type === "issue_draft" && body.draft_id !== undefined) {
      const entry = drafts.entry(body.draft_id);
      // A forked chat has the cards of the first one, whose drafts they stay.
      if (entry.state === "ready" && entry.value.state === "draft" && !isAway(entry.value.thread_id ?? ""))
        return [{ itemId, kind: "draft", id: body.draft_id, title: entry.value.title }];
    }
    if (body.type === "skill_card" && body.skill_id !== undefined) {
      const entry = skills.entry(body.skill_id);
      if (entry.state === "ready" && entry.value.state === "open")
        return [{ itemId, kind: "skill", id: body.skill_id, title: entry.value.name }];
    }
    if (body.type === "after_merge_card" && body.suggestion_id !== undefined) {
      const entry = commands.entry(body.suggestion_id);
      if (entry.state === "ready" && entry.value.state === "open" && !isAway(entry.value.thread_id))
        return [{ itemId, kind: "command", id: body.suggestion_id, title: entry.value.command }];
    }
    if (body.type === "approval" && body.state === "pending" && !inSight().includes(itemId))
      return [{ itemId, kind: "approval", id: itemId, title: body.title }];
    return [];
  };

  return createMemo(() => {
    if (store.phase() !== "ready") return [];
    const here = store.cards();
    const before = older().filter((card) => !here.includes(card.id));
    const all = [...before, ...here.map((id) => store.item(id)())].flatMap(cardOf);
    // The same skill proposed again has a second card for the one proposal; the newer one stands for both.
    return all.filter((card, i) => !all.slice(i + 1).some((later) => later.kind === card.kind && later.id === card.id));
  });
}
